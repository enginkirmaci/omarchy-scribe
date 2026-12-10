//! Capture two seconds of the default microphone into a spooled WAV.
//!
//! `cargo run --example capture_probe -- /tmp/scribe-take` then `ffprobe` the
//! printed path. This is the manual check for T08; the daemon uses the same
//! two types.

use std::path::PathBuf;

use scribe::audio::{PwRecord, SoundSource};
use scribe::spool::Spool;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/scribe-take"));
    let mut spool = Spool::create(&dir)?;
    let mut source = PwRecord::spawn(None)?;

    for _ in 0..20 {
        let Some(chunk) = source.next_chunk().await? else {
            break;
        };
        spool.write(&chunk)?;
    }
    source.stop().await;

    println!("{}", spool.finish()?.display());
    Ok(())
}
