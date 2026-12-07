//! The alarm click. Silently does nothing without the `sound` feature or an
//! audio device.

#[cfg(feature = "sound")]
mod imp {
    use std::io::Cursor;

    use rodio::{Decoder, OutputStream, OutputStreamBuilder, Sink};

    const CLICK: &[u8] = include_bytes!("../assets/clicky-8-bit-sfx.wav");

    pub struct Sound(Option<(OutputStream, Sink)>);

    impl Sound {
        pub fn new() -> Sound {
            match OutputStreamBuilder::open_default_stream() {
                Ok(mut stream) => {
                    stream.log_on_drop(false);
                    let sink = Sink::connect_new(stream.mixer());
                    Sound(Some((stream, sink)))
                }
                Err(e) => {
                    eprintln!("sound disabled: {e}");
                    Sound(None)
                }
            }
        }

        /// Plays the click unless it is already playing.
        pub fn play(&self) {
            if let Some((_, sink)) = &self.0
                && sink.empty()
                && let Ok(click) = Decoder::new(Cursor::new(CLICK))
            {
                sink.append(click);
            }
        }
    }
}

#[cfg(not(feature = "sound"))]
mod imp {
    pub struct Sound;

    impl Sound {
        pub fn new() -> Sound {
            Sound
        }
        pub fn play(&self) {}
    }
}

pub use imp::Sound;
