use std::process::ExitCode;

use scribe::cli;
use scribe::config::Config;
use scribe::daemon;
use scribe::doctor;
use scribe::ipc::{self, Command, IpcError};
use scribe::key;
use scribe::paths::{Env, Paths};
use scribe::recovery;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None => {
            println!("scribe {}", scribe::VERSION);
            ExitCode::SUCCESS
        }
        Some("--version" | "-V") => {
            println!("scribe {}", scribe::VERSION);
            ExitCode::SUCCESS
        }
        Some("--help" | "-h") => {
            println!(
                "scribe {}\n\nUsage: scribe [--version] [--help]\n\
                 \x20      scribe daemon\n\
                 \x20      scribe toggle|start|stop|status [--json]|quit\n\
                 \x20      scribe doctor [--json] [--online]\n\
                 \x20      scribe retry-last | verify-key\n\
                 \x20      scribe config path|check\n\
                 \x20      scribe history [--json] [--limit N]\n\
                 \x20      scribe settings [--json] | settings set <key> <value> ...\n\
                 \x20      scribe history search <text> [--json]\n\
                 \x20      scribe history clear --yes\n\
                 \x20      scribe usage [--json]\n\
                 \x20      scribe copy-last|paste-last [--id <entry>]\n\
                 \x20      scribe transcribe --file <wav> [--mode batch|realtime]\n\
                 \x20             [--json] [--events] [--pace realtime|none]\n\n\
                 Dictation commands talk to the running daemon over its local socket.",
                scribe::VERSION
            );
            ExitCode::SUCCESS
        }
        Some("daemon") => daemon_command(),
        Some("toggle") => control_command(Command::Toggle, false),
        Some("start") => control_command(Command::Start, false),
        Some("stop") => control_command(Command::Stop, false),
        Some("status") => {
            let json = match args.next().as_deref() {
                None => false,
                Some("--json") => true,
                Some(other) => {
                    eprintln!("scribe: unknown status argument `{other}`");
                    return ExitCode::from(2);
                }
            };
            control_command(Command::Status, json)
        }
        Some("quit") => control_command(Command::Quit, false),
        Some("doctor") => doctor_command(args),
        Some("retry-last") => retry_last_command(),
        Some("verify-key") => verify_key_command(),
        Some("config") => config_command(args),
        Some("history") => history_command(args),
        Some("usage") => usage_command(args),
        Some("settings") => settings_command(args),
        Some("copy-last") => last_transcript_command(false, args),
        Some("paste-last") => last_transcript_command(true, args),
        Some("transcribe") => transcribe_command(args),
        Some(other) => {
            eprintln!("scribe: unknown argument `{other}`");
            eprintln!(
                "Usage: scribe [--version] [--help] [daemon] [toggle|start|stop|status [--json]|quit] [config path|check] [history ...] [transcribe ...]"
            );
            ExitCode::from(2)
        }
    }
}

fn doctor_command(args: impl Iterator<Item = String>) -> ExitCode {
    let args: Vec<String> = args.collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{}", doctor::USAGE);
        return ExitCode::SUCCESS;
    }
    let options = match doctor::parse_args(args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("scribe: {error}");
            eprintln!("{}", doctor::USAGE);
            return ExitCode::from(2);
        }
    };
    let report = doctor::run(&Env::from_process(), &options);
    print!("{}", report.render(options.json));
    ExitCode::from(report.exit_code())
}

fn retry_last_command() -> ExitCode {
    let env = Env::from_process();
    let paths = match Paths::discover(&env) {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    let (config, warnings) = match Config::load(&paths.config_file) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    for warning in &warnings {
        eprintln!("scribe: warning: {warning}");
    }
    let loaded_key = key::load(&paths, &config, &env);
    for warning in &loaded_key.warnings {
        eprintln!("scribe: warning: {warning}");
    }
    let runtime = match current_runtime() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(recovery::run(&config, &paths, loaded_key.key.as_ref()));
    println!("{}", result.line());
    if result.failed() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn verify_key_command() -> ExitCode {
    let env = Env::from_process();
    let paths = match Paths::discover(&env) {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    let (config, warnings) = match Config::load(&paths.config_file) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    for warning in &warnings {
        eprintln!("scribe: warning: {warning}");
    }
    let loaded_key = key::load(&paths, &config, &env);
    for warning in &loaded_key.warnings {
        eprintln!("scribe: warning: {warning}");
    }
    let Some(key) = loaded_key.key.as_ref() else {
        eprintln!("scribe: no ElevenLabs API key; run `scribe config check`");
        return ExitCode::FAILURE;
    };
    let runtime = match current_runtime() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    let check = runtime.block_on(recovery::verify_key(key));
    println!("{check}");
    if check.is_valid() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn daemon_command() -> ExitCode {
    let env = Env::from_process();
    let paths = match Paths::discover(&env) {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    let (config, warnings) = match Config::load(&paths.config_file) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    for warning in &warnings {
        eprintln!("scribe: warning: {warning}");
    }
    let loaded_key = key::load(&paths, &config, &env);
    for warning in &loaded_key.warnings {
        eprintln!("scribe: warning: {warning}");
    }

    match recovery::prune_now(&paths.recordings_dir()) {
        Ok(report) if !report.deleted.is_empty() => eprintln!("scribe: {}", report.line()),
        Ok(_) => {}
        Err(error) => eprintln!("scribe: warning: cannot prune recordings: {error}"),
    }

    let socket = match ipc::socket_path(&paths) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    let runtime = match current_runtime() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    let key_present = loaded_key.key.is_some();
    let (session, live) = runtime.block_on(daemon::build_session(&config, &paths, loaded_key.key));
    let settings = scribe::settings::SettingsSource::new(paths.config_file.clone(), key_present)
        .restarting(true);
    let daemon = match runtime.block_on(daemon::Daemon::bind(socket.clone(), session, live)) {
        Ok(daemon) => daemon.with_settings(settings, config),
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    eprintln!("scribe: listening on {}", socket.display());
    if let Err(error) = runtime.block_on(daemon.run()) {
        eprintln!("scribe: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn control_command(command: Command, json: bool) -> ExitCode {
    let env = Env::from_process();
    let paths = match Paths::discover(&env) {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    let socket = match ipc::socket_path(&paths) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    let runtime = match current_runtime() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(cli::request(&socket, command)) {
        Ok(response) if response.ok => {
            if command == Command::Status {
                if let Some(status) = &response.status {
                    println!("{}", cli::render_status(status, json));
                }
            }
            ExitCode::SUCCESS
        }
        Ok(response) => {
            eprintln!(
                "scribe: {}",
                response
                    .error
                    .unwrap_or_else(|| "the daemon refused the command".to_string())
            );
            ExitCode::FAILURE
        }
        Err(error) => {
            if matches!(error, IpcError::NotRunning) {
                eprintln!("{}", ipc::NOT_RUNNING);
            } else {
                eprintln!("scribe: {error}");
            }
            ExitCode::FAILURE
        }
    }
}

fn current_runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("cannot start the async runtime: {error}"))
}

fn transcribe_command(args: impl Iterator<Item = String>) -> ExitCode {
    let args: Vec<String> = args.collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{}", scribe::transcribe::USAGE);
        return ExitCode::SUCCESS;
    }
    let options = match scribe::transcribe::parse_args(args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("scribe: {error}");
            eprintln!("{}", scribe::transcribe::USAGE);
            return ExitCode::from(2);
        }
    };

    let env = Env::from_process();
    let paths = match Paths::discover(&env) {
        Ok(paths) => paths,
        Err(error) => return transcribe_setup_failure(&options, error.to_string()),
    };
    let (config, warnings) = match Config::load(&paths.config_file) {
        Ok(loaded) => loaded,
        Err(error) => return transcribe_setup_failure(&options, error.to_string()),
    };
    for warning in &warnings {
        eprintln!("scribe: warning: {warning}");
    }
    let loaded_key = key::load(&paths, &config, &env);
    for warning in &loaded_key.warnings {
        eprintln!("scribe: warning: {warning}");
    }

    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            return transcribe_setup_failure(
                &options,
                format!("cannot start the async runtime: {error}"),
            );
        }
    };

    let mut events: Box<dyn std::io::Write> = if !options.events {
        Box::new(std::io::sink())
    } else if options.json {
        // Keep stdout parseable when both debugging output and JSON are asked for.
        Box::new(std::io::stderr())
    } else {
        Box::new(std::io::stdout())
    };

    let result = runtime.block_on(scribe::transcribe::run(
        &options,
        &config,
        &paths,
        loaded_key.key.as_ref(),
        events.as_mut(),
    ));

    if options.json {
        println!("{}", result.output.to_json());
    } else if result.success {
        println!("{}", result.output.text);
    }
    if !result.success {
        if let Some(error) = &result.output.error {
            eprintln!("scribe: {error}");
        }
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// Even a setup failure must leave `--json` parseable.
fn transcribe_setup_failure(options: &scribe::transcribe::Options, error: String) -> ExitCode {
    if options.json {
        let model = match options.mode {
            scribe::transcribe::Mode::Batch => scribe::transcribe::BATCH_MODEL.to_string(),
            scribe::transcribe::Mode::Realtime => Config::default().model,
        };
        let output = scribe::transcribe::Transcription {
            text: String::new(),
            segments: Vec::new(),
            model,
            duration_s: 0.0,
            error: Some(error.clone()),
        };
        println!("{}", output.to_json());
    }
    eprintln!("scribe: {error}");
    ExitCode::FAILURE
}

const SETTINGS_USAGE: &str = "Usage: scribe settings [--json]\n\
       scribe settings set <key> <value> [<key> <value> ...]\n\
\n\
Keys: model, language, commit, vad_silence_threshold_secs, inject, osd, tones.";

/// `scribe settings`: read or change the panel's settings over the daemon.
///
/// The daemon validates, writes `config.toml` atomically (keeping comments)
/// and restarts itself so the change applies. A rejected value leaves both the
/// file and the running daemon untouched.
/// `scribe copy-last` / `scribe paste-last [--id <entry>]`: one history entry
/// copied or pasted once. Without `--id` it is the newest one. This is the
/// panel's action path and a recovery tool when a session's text did not land.
fn last_transcript_command(paste: bool, mut args: impl Iterator<Item = String>) -> ExitCode {
    use scribe::inject::{OmarchyPaste, PasteSink};

    let mut id: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--id" => match args.next() {
                Some(value) if !value.trim().is_empty() => id = Some(value),
                _ => {
                    eprintln!("scribe: --id needs an entry id from `scribe history --json`");
                    return ExitCode::from(2);
                }
            },
            other => {
                eprintln!("scribe: unknown argument `{other}`");
                eprintln!(
                    "Usage: scribe {} [--id <entry>]",
                    if paste { "paste-last" } else { "copy-last" }
                );
                return ExitCode::from(2);
            }
        }
    }

    let env = Env::from_process();
    let paths = match Paths::discover(&env) {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    let (config, _warnings, _error) = Config::load_or_default(&paths.config_file);
    let (history, warnings) = scribe::history::History::open(paths.history_file());
    for warning in warnings {
        eprintln!("scribe: {warning}");
    }
    let entry = match id.as_deref() {
        None => history.entries().last(),
        Some(id) => match history.entries().iter().rev().find(|entry| entry.id == id) {
            Some(entry) => Some(entry),
            None => {
                eprintln!("scribe: no history entry with id `{id}`");
                return ExitCode::FAILURE;
            }
        },
    };
    let Some(entry) = entry else {
        eprintln!("scribe: no transcript in the history yet");
        return ExitCode::FAILURE;
    };
    if entry.text.trim().is_empty() {
        eprintln!(
            "scribe: history entry `{}` has no text to {}",
            entry.id,
            if paste { "paste" } else { "copy" }
        );
        return ExitCode::FAILURE;
    }
    let runtime = match current_runtime() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    let sink = OmarchyPaste::new(&config);
    let result = if paste {
        runtime.block_on(sink.paste(&entry.text))
    } else {
        runtime.block_on(sink.copy(&entry.text))
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("scribe: {error}");
            ExitCode::FAILURE
        }
    }
}

fn settings_command(args: impl Iterator<Item = String>) -> ExitCode {
    let mut rest: Vec<String> = args.collect();
    if rest.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{SETTINGS_USAGE}");
        return ExitCode::SUCCESS;
    }

    let json = rest.iter().any(|arg| arg == "--json");
    rest.retain(|arg| arg != "--json");

    let request = match rest.first().map(String::as_str) {
        None | Some("get") => {
            if rest.len() > 1 {
                eprintln!("scribe: settings takes no arguments after `get`");
                eprintln!("{SETTINGS_USAGE}");
                return ExitCode::from(2);
            }
            ipc::Request::new(Command::SettingsGet)
        }
        Some("set") => {
            let pairs = &rest[1..];
            if pairs.is_empty() || pairs.len() % 2 != 0 {
                eprintln!("scribe: settings set needs key/value pairs");
                eprintln!("{SETTINGS_USAGE}");
                return ExitCode::from(2);
            }
            let mut changes = std::collections::BTreeMap::new();
            for pair in pairs.chunks(2) {
                changes.insert(pair[0].clone(), pair[1].clone());
            }
            ipc::Request::settings_set(changes)
        }
        Some(other) => {
            eprintln!("scribe: unknown settings argument `{other}`");
            eprintln!("{SETTINGS_USAGE}");
            return ExitCode::from(2);
        }
    };

    let env = Env::from_process();
    let paths = match Paths::discover(&env) {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    let socket = match ipc::socket_path(&paths) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    let runtime = match current_runtime() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(cli::send(&socket, &request)) {
        Ok(response) if response.ok => {
            if let Some(settings) = &response.settings {
                println!("{}", cli::render_settings(settings, json));
            }
            if let Some(note) = &response.note {
                eprintln!("scribe: {note}");
            }
            ExitCode::SUCCESS
        }
        Ok(response) => {
            eprintln!(
                "scribe: {}",
                response
                    .error
                    .unwrap_or_else(|| "the daemon refused the request".to_string())
            );
            ExitCode::FAILURE
        }
        Err(error) => {
            if matches!(error, IpcError::NotRunning) {
                eprintln!("{}", ipc::NOT_RUNNING);
            } else {
                eprintln!("scribe: {error}");
            }
            ExitCode::FAILURE
        }
    }
}

const HISTORY_USAGE: &str = "Usage: scribe history [--json] [--limit N]\n\
       scribe history search <text> [--json] [--limit N]\n\
       scribe history clear [--yes]";

/// `scribe history`: read, search or clear the JSON history file.
///
/// Reads never rewrite the file; `clear` is the only mutation and needs
/// `--yes` so a shell completion cannot wipe it by accident.
fn history_command(mut args: impl Iterator<Item = String>) -> ExitCode {
    let mut rest: Vec<String> = args.by_ref().collect();
    if rest.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{HISTORY_USAGE}");
        return ExitCode::SUCCESS;
    }

    let json = rest.iter().any(|arg| arg == "--json");
    rest.retain(|arg| arg != "--json");

    let mut limit = 20usize;
    let mut index = 0;
    while index < rest.len() {
        if rest[index] == "--limit" {
            let Some(value) = rest.get(index + 1) else {
                eprintln!("scribe: --limit needs a number");
                return ExitCode::from(2);
            };
            limit = match value.parse() {
                Ok(value) => value,
                Err(_) => {
                    eprintln!("scribe: --limit `{value}` is not a number");
                    return ExitCode::from(2);
                }
            };
            rest.drain(index..=index + 1);
            continue;
        }
        index += 1;
    }

    let paths = match Paths::discover(&Env::from_process()) {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::from(1);
        }
    };
    let (mut history, warnings) = scribe::history::History::open(paths.history_file());
    for warning in warnings {
        eprintln!("scribe: {warning}");
    }

    let action = rest.first().map(String::as_str);
    match action {
        Some("clear") => {
            if !rest.iter().any(|arg| arg == "--yes") {
                println!("This removes {} history entries.", history.len());
                println!("Run `scribe history clear --yes` to confirm.");
                return ExitCode::SUCCESS;
            }
            match history.clear() {
                Ok(()) => {
                    println!("history cleared");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("scribe: cannot clear the history: {error}");
                    ExitCode::from(1)
                }
            }
        }
        Some("search") => {
            let query = rest[1..].join(" ");
            if query.trim().is_empty() {
                eprintln!("scribe: history search needs a text");
                eprintln!("{HISTORY_USAGE}");
                return ExitCode::from(2);
            }
            let found = history.search(&query);
            print_entries(&found, limit, json);
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("scribe: unknown history argument `{other}`");
            eprintln!("{HISTORY_USAGE}");
            ExitCode::from(2)
        }
        None => {
            let entries: Vec<&scribe::history::Entry> = history.entries().iter().rev().collect();
            print_entries(&entries, limit, json);
            ExitCode::SUCCESS
        }
    }
}

fn print_entries(entries: &[&scribe::history::Entry], limit: usize, json: bool) {
    let limit = if limit == 0 { entries.len() } else { limit };
    let selected: Vec<&scribe::history::Entry> = entries.iter().take(limit).copied().collect();
    if json {
        match serde_json::to_string_pretty(&selected) {
            Ok(text) => println!("{text}"),
            Err(error) => eprintln!("scribe: cannot render the history: {error}"),
        }
        return;
    }
    if selected.is_empty() {
        println!("no dictations yet");
        return;
    }
    for entry in selected {
        println!("{}", scribe::history::render_line(entry));
    }
}

const USAGE_USAGE: &str = "Usage: scribe usage [--json]\n\
       \n\
       Audio in the history file: this month (UTC) and all time. No network\n\
       call and no key — the account endpoint reports character credits, not\n\
       dictation hours, so this is measured from what was actually dictated.";

/// `scribe usage`: how much was dictated, from the local history.
fn usage_command(args: impl Iterator<Item = String>) -> ExitCode {
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            "--help" | "-h" => {
                println!("{USAGE_USAGE}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("scribe: unknown usage argument `{other}`");
                eprintln!("{USAGE_USAGE}");
                return ExitCode::from(2);
            }
        }
    }

    let env = Env::from_process();
    let paths = match Paths::discover(&env) {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };
    let (history, warnings) = scribe::history::History::open(paths.history_file());
    for warning in warnings {
        eprintln!("scribe: {warning}");
    }
    let report = scribe::usage::Report::from_entries(history.entries(), scribe::history::now_ms());
    if json {
        match report.to_json() {
            Ok(text) => println!("{text}"),
            Err(error) => {
                eprintln!("scribe: cannot render the usage: {error}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        println!("{}", report.render());
    }
    ExitCode::SUCCESS
}

fn config_command(mut args: impl Iterator<Item = String>) -> ExitCode {
    let env = Env::from_process();
    let paths = match Paths::discover(&env) {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("scribe: {error}");
            return ExitCode::FAILURE;
        }
    };

    match args.next().as_deref() {
        Some("path") => {
            println!("config={}", paths.config_file.display());
            println!("key={}", paths.key_file.display());
            println!("legacy_key={}", paths.legacy_key_file.display());
            println!("state={}", paths.state_dir.display());
            println!("language={}", paths.language_file.display());
            if let Some(runtime) = paths.runtime_dir {
                println!("runtime={}", runtime.display());
            }
            ExitCode::SUCCESS
        }
        Some("check") => {
            let (config, warnings) = match Config::load(&paths.config_file) {
                Ok(loaded) => loaded,
                Err(error) => {
                    eprintln!("scribe: {error}");
                    return ExitCode::FAILURE;
                }
            };
            let loaded_key = key::load(&paths, &config, &env);
            for warning in warnings.iter().chain(loaded_key.warnings.iter()) {
                eprintln!("scribe: warning: {warning}");
            }
            println!("config: ok ({})", paths.config_file.display());
            match (loaded_key.key.as_ref(), loaded_key.source) {
                (Some(_), Some(source)) => println!("key: present ({source})"),
                _ => println!("key: missing"),
            }
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("scribe: unknown config command `{other}`");
            eprintln!("Usage: scribe config path|check");
            ExitCode::from(2)
        }
        None => {
            eprintln!("Usage: scribe config path|check");
            ExitCode::from(2)
        }
    }
}
