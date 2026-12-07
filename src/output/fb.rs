//! Direct output to the Linux framebuffer, no display server needed.

use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;

use anyhow::{Context, Result, bail, ensure};
use opencv::core::{CV_8UC3, Mat};
use opencv::prelude::*;

use super::{Input, Output, Terminal};

// From <linux/fb.h> and <linux/kd.h>.
const FBIOGET_VSCREENINFO: u32 = 0x4600;
const FBIOPUT_VSCREENINFO: u32 = 0x4601;
const FBIOGET_FSCREENINFO: u32 = 0x4602;
const FBIOPAN_DISPLAY: u32 = 0x4606;
const FBIO_WAITFORVSYNC: u32 = 0x4004_4620;
const FB_ACTIVATE_VBL: u32 = 16;
const FB_VISUAL_TRUECOLOR: u32 = 2;
const FB_VISUAL_DIRECTCOLOR: u32 = 4;
const KDSETMODE: u32 = 0x4B3A;
const KDGETMODE: u32 = 0x4B3B;
const KD_TEXT: libc::c_int = 0;
const KD_GRAPHICS: libc::c_int = 1;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Bitfield {
    pub offset: u32,
    pub length: u32,
    pub msb_right: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VarInfo {
    xres: u32,
    yres: u32,
    xres_virtual: u32,
    yres_virtual: u32,
    xoffset: u32,
    yoffset: u32,
    bits_per_pixel: u32,
    grayscale: u32,
    red: Bitfield,
    green: Bitfield,
    blue: Bitfield,
    transp: Bitfield,
    nonstd: u32,
    /// How a change is applied (FB_ACTIVATE_*).
    activate: u32,
    /// height, width, accel_flags, timings, rotate, colorspace, reserved.
    rest: [u32; 18],
}

#[repr(C)]
struct FixInfo {
    id: [u8; 16],
    smem_start: libc::c_ulong,
    smem_len: u32,
    kind: u32,
    type_aux: u32,
    visual: u32,
    xpanstep: u16,
    ypanstep: u16,
    ywrapstep: u16,
    line_length: u32,
    mmio_start: libc::c_ulong,
    mmio_len: u32,
    accel: u32,
    capabilities: u16,
    reserved: [u16; 2],
}

const _: () = assert!(size_of::<VarInfo>() == 160);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<FixInfo>() == 80);

/// How pixels are laid out in framebuffer memory.
#[derive(Clone, Copy)]
pub struct Format {
    pub width: usize,
    pub height: usize,
    /// Bytes from one row to the next, which may include padding.
    pub stride: usize,
    /// Byte position of the visible top-left pixel.
    pub origin: usize,
    pub bytes: usize,
    pub red: Bitfield,
    pub green: Bitfield,
    pub blue: Bitfield,
    pub alpha: Bitfield,
}

impl Format {
    fn validate(&self, memory: usize) -> Result<()> {
        ensure!(self.width > 0 && self.height > 0, "framebuffer has no size");
        ensure!(
            (2..=4).contains(&self.bytes),
            "only 16, 24 and 32 bit framebuffers are supported"
        );
        for f in [self.red, self.green, self.blue, self.alpha] {
            ensure!(
                f.length <= 16 && f.offset + f.length <= 32 && f.msb_right == 0,
                "unsupported framebuffer color layout"
            );
        }
        let row = self.width * self.bytes;
        ensure!(self.stride >= row, "framebuffer row length is inconsistent");
        let end = (self.height - 1)
            .checked_mul(self.stride)
            .and_then(|v| v.checked_add(self.origin))
            .and_then(|v| v.checked_add(row));
        ensure!(
            end.is_some_and(|e| e <= memory),
            "framebuffer memory is smaller than the screen"
        );
        Ok(())
    }

    fn pack(&self, b: u8, g: u8, r: u8) -> u32 {
        let put = |v: u8, f: Bitfield| -> u32 {
            if f.length == 0 {
                return 0;
            }
            let max = (1u32 << f.length) - 1;
            ((u32::from(v) * max + 127) / 255) << f.offset
        };
        put(r, self.red) | put(g, self.green) | put(b, self.blue) | put(255, self.alpha)
    }

    /// Byte positions of r, g, b and alpha when every channel is a whole byte
    /// of a 32 bit pixel, which is what nearly every modern display uses.
    fn byte_positions(&self) -> Option<(usize, usize, usize, Option<usize>)> {
        let whole = |f: Bitfield| f.length == 8 && f.offset.is_multiple_of(8);
        (self.bytes == 4 && whole(self.red) && whole(self.green) && whole(self.blue)).then(|| {
            let at = |f: Bitfield| (f.offset / 8) as usize;
            (
                at(self.red),
                at(self.green),
                at(self.blue),
                whole(self.alpha).then(|| at(self.alpha)),
            )
        })
    }

    /// Copies a packed BGR image of exactly the screen size into `memory`.
    /// `validate` must have succeeded for `memory.len()`.
    pub fn draw(&self, bgr: &[u8], memory: &mut [u8], line: &mut Vec<u8>) {
        let fast = self.byte_positions();
        for (y, src) in bgr
            .chunks_exact(self.width * 3)
            .take(self.height)
            .enumerate()
        {
            line.clear();
            if let Some((r, g, b, a)) = fast {
                line.resize(self.width * 4, 0);
                for (out, p) in line.chunks_exact_mut(4).zip(src.chunks_exact(3)) {
                    out[b] = p[0];
                    out[g] = p[1];
                    out[r] = p[2];
                    if let Some(a) = a {
                        out[a] = 255;
                    }
                }
            } else {
                for p in src.chunks_exact(3) {
                    let value = self.pack(p[0], p[1], p[2]).to_le_bytes();
                    line.extend_from_slice(&value[..self.bytes]);
                }
            }
            // Build each row in normal RAM, then write it in one go.
            let at = self.origin + y * self.stride;
            memory[at..at + line.len()].copy_from_slice(line);
        }
    }
}

struct Mapping {
    ptr: *mut u8,
    len: usize,
}

impl Mapping {
    fn slice(&mut self) -> &mut [u8] {
        // SAFETY: ptr/len describe a live mapping owned by self.
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: exactly the region returned by mmap.
        unsafe { libc::munmap(self.ptr.cast(), self.len) };
    }
}

/// Stops the text console from drawing over us; restores it when dropped.
struct GraphicsConsole {
    previous: libc::c_int,
}

impl GraphicsConsole {
    fn enter() -> Option<GraphicsConsole> {
        let mut previous: libc::c_int = 0;
        // SAFETY: KDGETMODE writes one int; KDSETMODE takes an int by value.
        // Both fail harmlessly when stdin is not a virtual console.
        unsafe {
            if libc::ioctl(libc::STDIN_FILENO, KDGETMODE as _, &mut previous) != 0
                || libc::ioctl(libc::STDIN_FILENO, KDSETMODE as _, KD_GRAPHICS) != 0
            {
                return None;
            }
        }
        // Left in graphics mode by a run that was killed: restore to text.
        if previous == KD_GRAPHICS {
            previous = KD_TEXT;
        }
        Some(GraphicsConsole { previous })
    }
}

impl Drop for GraphicsConsole {
    fn drop(&mut self) {
        // SAFETY: as in `enter`.
        unsafe { libc::ioctl(libc::STDIN_FILENO, KDSETMODE as _, self.previous) };
    }
}

pub struct Framebuffer {
    /// Layout of the first page; `origin` is that page's first pixel.
    format: Format,
    /// 2 when the driver lets us flip between two pages, otherwise 1.
    pages: usize,
    /// The page that is drawn into next.
    back: usize,
    /// FBIO_WAITFORVSYNC works (single page only).
    vsync: bool,
    original: VarInfo,
    memory: Mapping,
    line: Vec<u8>,
    _file: File,
    // Field order matters: the console is restored before the terminal.
    _console: Option<GraphicsConsole>,
    terminal: Terminal,
}

impl Framebuffer {
    pub fn open(path: &str) -> Result<Framebuffer> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .with_context(|| format!("cannot open {path} (is your user in the 'video' group?)"))?;
        let fd = file.as_raw_fd();
        let mut var = VarInfo::default();
        // SAFETY: FixInfo is plain old data, all zeroes is a valid value.
        let mut fix: FixInfo = unsafe { std::mem::zeroed() };
        let read = |var: &mut VarInfo, fix: &mut FixInfo| unsafe {
            // SAFETY: each ioctl fills the matching repr(C) struct.
            libc::ioctl(fd, FBIOGET_VSCREENINFO as _, var) == 0
                && libc::ioctl(fd, FBIOGET_FSCREENINFO as _, fix) == 0
        };
        if !read(&mut var, &mut fix) {
            bail!(
                "{path} is not a framebuffer: {}",
                std::io::Error::last_os_error()
            );
        }
        let original = var;
        // Ask for twice the height: the second half becomes a back buffer that
        // is flipped in with a pan, which avoids tearing. Many drivers refuse.
        let mut pages = 1;
        if var.yres_virtual < var.yres * 2 {
            let mut want = var;
            want.yres_virtual = var.yres * 2;
            want.yoffset = 0;
            // SAFETY: PUT_VSCREENINFO reads a repr(C) VarInfo.
            let put = unsafe { libc::ioctl(fd, FBIOPUT_VSCREENINFO as _, &mut want) } == 0;
            if !(put && read(&mut var, &mut fix)) {
                var = original;
                read(&mut var, &mut fix);
            }
        }
        if var.yres_virtual >= var.yres * 2
            && u64::from(fix.smem_len) >= 2 * u64::from(fix.line_length) * u64::from(var.yres)
        {
            pages = 2;
        } else if var.yres_virtual != original.yres_virtual {
            // Not usable after all: put back what the driver had.
            let mut back = original;
            // SAFETY: as above.
            unsafe { libc::ioctl(fd, FBIOPUT_VSCREENINFO as _, &mut back) };
            read(&mut var, &mut fix);
        }
        ensure!(
            matches!(fix.visual, FB_VISUAL_TRUECOLOR | FB_VISUAL_DIRECTCOLOR),
            "unsupported framebuffer visual {}",
            fix.visual
        );
        let bytes = var.bits_per_pixel.div_ceil(8) as usize;
        // mmap starts at a page boundary; the screen memory may begin later.
        // SAFETY: sysconf has no preconditions.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(1) as libc::c_ulong;
        let shift = (fix.smem_start % page) as usize;
        let format = Format {
            width: var.xres as usize,
            height: var.yres as usize,
            stride: fix.line_length as usize,
            origin: shift
                + var.yoffset as usize * fix.line_length as usize
                + var.xoffset as usize * bytes,
            bytes,
            red: var.red,
            green: var.green,
            blue: var.blue,
            alpha: var.transp,
        };
        let len = shift + fix.smem_len as usize;
        for page in 0..pages {
            Format {
                origin: format.origin + page * format.height * format.stride,
                ..format
            }
            .validate(len)?;
        }
        // SAFETY: mapping the device for its reported memory size.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            bail!("cannot map {path}: {}", std::io::Error::last_os_error());
        }
        println!(
            "framebuffer {path}: {}x{}, {} bpp, {}",
            format.width,
            format.height,
            var.bits_per_pixel,
            if pages == 2 {
                "double buffered"
            } else {
                "single buffered (driver has no page flipping)"
            }
        );
        let terminal = Terminal::new()?;
        Ok(Framebuffer {
            format,
            pages,
            back: pages - 1,
            vsync: true,
            original,
            memory: Mapping {
                ptr: ptr.cast(),
                len,
            },
            line: Vec::new(),
            _file: file,
            _console: GraphicsConsole::enter(),
            terminal,
        })
    }

    /// Shows page `page` (the screen is `height` rows high, pages follow each other).
    fn flip_to(&self, page: usize) -> bool {
        let mut var = self.original;
        var.yres_virtual = (self.format.height * 2) as u32;
        var.yoffset = (page * self.format.height) as u32;
        var.activate = FB_ACTIVATE_VBL;
        // SAFETY: PAN_DISPLAY reads a repr(C) VarInfo.
        unsafe { libc::ioctl(self._file.as_raw_fd(), FBIOPAN_DISPLAY as _, &mut var) == 0 }
    }

    fn wait_vsync(&mut self) {
        if self.vsync {
            let mut arg: u32 = 0;
            // SAFETY: WAITFORVSYNC reads one u32.
            let ok = unsafe {
                libc::ioctl(self._file.as_raw_fd(), FBIO_WAITFORVSYNC as _, &mut arg) == 0
            };
            self.vsync = ok;
        }
    }

    pub fn size(&self) -> (i32, i32) {
        (self.format.width as i32, self.format.height as i32)
    }
}

impl Drop for Framebuffer {
    fn drop(&mut self) {
        // Show the first page again and give the driver back its own settings.
        if self.pages == 2 {
            self.flip_to(0);
            let mut var = self.original;
            // SAFETY: PUT_VSCREENINFO reads a repr(C) VarInfo.
            unsafe { libc::ioctl(self._file.as_raw_fd(), FBIOPUT_VSCREENINFO as _, &mut var) };
        }
    }
}

impl Output for Framebuffer {
    fn present(&mut self, frame: &Mat) -> Result<()> {
        ensure!(
            frame.typ() == CV_8UC3
                && frame.is_continuous()
                && (frame.cols(), frame.rows()) == self.size(),
            "frame does not match the framebuffer"
        );
        let f = self.format;
        let at = |page: usize| Format {
            origin: f.origin + page * f.height * f.stride,
            ..f
        };
        if self.pages == 1 {
            self.wait_vsync();
            let format = at(0);
            format.draw(frame.data_bytes()?, self.memory.slice(), &mut self.line);
            return Ok(());
        }
        // Draw the hidden page, then show it.
        let format = at(self.back);
        format.draw(frame.data_bytes()?, self.memory.slice(), &mut self.line);
        if self.flip_to(self.back) {
            self.back = 1 - self.back;
        } else {
            // Flipping stopped working: draw straight on the first page.
            self.pages = 1;
            self.back = 0;
            self.flip_to(0);
        }
        Ok(())
    }

    fn poll(&mut self) -> Result<Vec<Input>> {
        self.terminal.poll()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn field(offset: u32, length: u32) -> Bitfield {
        Bitfield {
            offset,
            length,
            msb_right: 0,
        }
    }

    fn xrgb(stride: usize, origin: usize) -> Format {
        Format {
            width: 2,
            height: 2,
            stride,
            origin,
            bytes: 4,
            red: field(16, 8),
            green: field(8, 8),
            blue: field(0, 8),
            alpha: field(24, 0),
        }
    }

    #[test]
    fn writes_32bpp_with_padding_and_offset() {
        let f = xrgb(12, 4);
        f.validate(28).unwrap();
        let img = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let mut mem = [0xEEu8; 28];
        f.draw(&img, &mut mem, &mut Vec::new());
        assert_eq!(mem[..4], [0xEE; 4]);
        assert_eq!(mem[4..12], [1, 2, 3, 0, 4, 5, 6, 0]);
        assert_eq!(mem[12..16], [0xEE; 4]);
        assert_eq!(mem[16..24], [7, 8, 9, 0, 10, 11, 12, 0]);
    }

    #[test]
    fn alpha_byte_is_opaque_and_other_layouts_still_work() {
        let f = Format {
            alpha: field(24, 8),
            ..xrgb(8, 0)
        };
        let mut mem = [0u8; 16];
        f.draw(
            &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
            &mut mem,
            &mut Vec::new(),
        );
        assert_eq!(mem[..8], [1, 2, 3, 255, 4, 5, 6, 255]);
        // BGRX order (red in the last byte).
        let g = Format {
            red: field(0, 8),
            blue: field(16, 8),
            ..xrgb(8, 0)
        };
        let mut mem = [0u8; 16];
        g.draw(
            &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
            &mut mem,
            &mut Vec::new(),
        );
        assert_eq!(mem[..4], [3, 2, 1, 0]);
        // 10 bit channels take the slow path.
        let h = Format {
            red: field(20, 10),
            green: field(10, 10),
            blue: field(0, 10),
            ..xrgb(8, 0)
        };
        assert!(h.byte_positions().is_none());
    }

    #[test]
    fn packs_rgb565() {
        let f = Format {
            bytes: 2,
            red: field(11, 5),
            green: field(5, 6),
            blue: field(0, 5),
            ..xrgb(4, 0)
        };
        assert_eq!(f.pack(0, 0, 255), 0xF800);
        assert_eq!(f.pack(0, 255, 0), 0x07E0);
        assert_eq!(f.pack(255, 0, 0), 0x001F);
        assert_eq!(f.pack(255, 255, 255), 0xFFFF);
    }

    #[test]
    fn rejects_impossible_layouts() {
        assert!(xrgb(8, 0).validate(15).is_err());
        assert!(xrgb(4, 0).validate(100).is_err());
        assert!(xrgb(8, usize::MAX).validate(100).is_err());
        assert!(
            Format {
                bytes: 1,
                ..xrgb(8, 0)
            }
            .validate(100)
            .is_err()
        );
    }
}
