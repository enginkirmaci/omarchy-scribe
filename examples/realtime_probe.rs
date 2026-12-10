//! Open one realtime session and read `session_started`, without sending audio.

use scribe::config::Config;
use scribe::key;
use scribe::paths::{Env, Paths};
use scribe::realtime::{RealtimeClient, RealtimeSettings, ServerEvent};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let paths = Paths::discover(&Env::from_process())?;
    let (config, _warnings) = Config::load(&paths.config_file)?;
    let loaded = key::load(&paths, &config, &Env::from_process());
    let key = loaded
        .key
        .ok_or("no API key: run `scribe config check` for the expected locations")?;
    let settings = RealtimeSettings::from_config(&config, &paths);

    let mut client = RealtimeClient::connect(&settings, &key).await?;
    match client.next_event().await? {
        Some(ServerEvent::SessionStarted { session_id }) => {
            println!(
                "session_started model={} session={session_id}",
                settings.model
            );
        }
        other => println!("unexpected first event: {other:?}"),
    }
    client.close().await;
    Ok(())
}
