use std::time::Duration;

use scribe::commit::{CommitClient, ZbusCommitClient};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let action = args.next().unwrap_or_else(|| "probe".to_string());
    let client = ZbusCommitClient::connect(Duration::from_millis(500)).await?;

    let ok = match action.as_str() {
        "probe" => client.probe().await?,
        "preedit" => {
            let text = args.next().unwrap_or_default();
            client.set_preedit(&text).await?
        }
        "commit" => {
            let text = args.next().unwrap_or_default();
            client.commit(&text).await?
        }
        other => return Err(format!("unknown action: {other}").into()),
    };
    println!("{ok}");
    Ok(())
}
