//! `nodecraft-cli`: the headless NodeCraft frontend.
//!
//! `mcp` serves the engine's commands to MCP clients over stdio. `commands`, `inspect`, `quote`
//! and `providers` read projects and the engine without changing them; `run` runs a project's
//! nodes and exports their results, leaving the project file as it was. `serve` offers a
//! project's techniques as a local HTTP API, and `webhook-secret` keeps the secret its webhooks are
//! signed with. `relay` passes projects shared live between peers. `plugin` packs, signs and lints plugin
//! packages. `batch` runs isolated CSV rows; `comfy` checks configured servers and imports workflows.

mod batch;
mod comfy;
mod control;
mod estimates;
mod inputs;
mod inspect;
mod listed;
mod mcp_http;
mod plugin;
mod project;
mod providers;
mod quote;
mod relay;
mod run;
mod serve;

use std::hash::{BuildHasher, RandomState};
use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;

use nodecraft_automation::mcp::{McpServer, ServeEnd, serve};
use nodecraft_engine::commands::Services;
use nodecraft_engine::secrets::{KeyringStore, register_key_service};
use nodecraft_types::{CanvasId, NodeId, ProjectId};

const USAGE: &str = "\
usage: nodecraft-cli <command>

commands:
  control         serve headless control JSON over stdin/stdout (a new, empty project)
  mcp             serve NodeCraft to an MCP client over stdin/stdout (a new, empty project)
  mcp --bridge [token-file]
                  serve the running app instead (started with `nodecraft --control`); the
                  token file defaults to control/control.json in the app's settings folder
  mcp [--bridge [token-file]] --listen [address]
                  serve over MCP Streamable HTTP at http://<address>/mcp instead of stdio, on
                  this computer only (default 127.0.0.1:41117). Clients send
                  `Authorization: Bearer <token>`: NODECRAFT_MCP_TOKEN, or a new token shown once
  commands [--full]
                  list the engine's commands; --full adds their parameters
  inspect <project.ncraft>
                  list a project's canvases and nodes, with which are stale or bypassed
  quote <project.ncraft|technique:name[@version]> [--technique <name|id[@version]>]
        [--input <name=value>]... [--canvas <id>] [--node <id>]... [--from-here]
        [--bypass <id>]... [--estimate]
                  price a run of the nodes and their upstream (default: every stale or never-run node);
                  nothing runs and nothing is charged
  run <project.ncraft|technique:name[@version]> [--technique <name|id[@version]>]
      [--input <name=value>]... [--canvas <id>] [--node <id>]... [--from-here] [--bypass <id>]...
      [--out <folder>] [--yes] [--estimate] [--ignore-budgets]
                  run the nodes and their stale upstream (default: every stale or never-run node)
                  and export their media results into the folder; a run that costs money, or
                  whose price isn't fully known, needs --yes (check it with `quote` first). The
                  project file is not changed. Stopping the CLI mid-run doesn't stop jobs a
                  provider already accepted; they may still be charged
  --from-here     with quote/run, run the nodes and what follows them that has to be made again,
                  and nothing before them: results there are used as they are, one that is out
                  of date is named, and a missing one stops the run
  --bypass        with quote/run, leave this node out: what is wired into it goes on past it, and
                  it costs nothing. The project file keeps its own switches
  --input         set a technique form input/parameter by its label or stable name, or set a
                  source card by its unique title/id (other parameters use title.parameter).
                  Media values are file paths; values follow the actual typed engine schema
  batch <target> --csv <file> [--input <name=value>]... [--technique <name|id[@version]>]
        [--out <existing folder>] [--quote] [--yes] [--estimate] [--keep-going]
        [--max-cost <CUR=amount>]... [--max-total <CUR=amount>] [--run-timeout <seconds>]
        [--ignore-budgets]
                  CSV headers name inputs. Validate every row and quote the aggregate before
                  generation. Each row gets a fresh document and its own output folder. A
                  failed row stops the batch unless --keep-going; --quote submits no generation
  --estimate      with quote/run/batch, ask providers for by-usage prices first (up to 62 seconds
                  per row).
                  This sends job inputs, including images, to their providers before run consent;
                  no generation is submitted or charged by the estimate
  --ignore-budgets
                  with run/batch/serve, go past the caps saved in the app's Budgets. Without it
                  they hold here too, counting what the app and every other NodeCraft program on
                  this computer spent; --max-cost and --max-total can only tighten them. What is
                  spent is recorded either way and shown in the app's Spending
  serve <project.ncraft> [--listen <addr>] [--token-file <path>] [--max-cost <CUR=amount>]...
        [--allow-unpriced] [--max-total <CUR=amount>] [--run-timeout <seconds>]
        [--webhook-allow <url>]... [--webhook-allow-private] [--ignore-budgets]
                  offer the project's published techniques as a local HTTP API (default
                  127.0.0.1:7341); requests need the bearer token written to the token file
                  (default control/serve.json in the app's settings folder). A run may spend
                  only up to --max-cost per currency (nothing without it), and a run whose price
                  isn't fully known needs --allow-unpriced; --max-total caps every run together
                  while the server runs. A run is cancelled and fails after --run-timeout
                  (default 3600 seconds). A run may name a webhook under a
                  --webhook-allow URL, called when it ends and signed with the webhook secret;
                  private addresses need --webhook-allow-private. The project file is not changed
  relay [--listen <addr>] [--store <folder> [--keep-days <n>] [--store-max-gib <n>]]
        [--tls-cert <pem file> --tls-key <pem file> [--tls-listen <addr>]]
        [--access-token-file <file>] [--per-address-connections <n>] [--per-address-rooms <n>]
        [--behind-proxy] [--room-max-mib <n>] [--status-minutes <n>]
                  pass projects shared live between the people working on them (default
                  127.0.0.1:7342). Each project gets a room whose random id is its key.
                  Without --store the relay keeps nothing on disk and a restart ends every
                  room; with it, each room, its share links and its media are kept in the
                  folder (named by a hash of the room id, never the id) and come back after a
                  restart. A room nobody used for --keep-days (default 30) is forgotten, and
                  past --store-max-gib (default 8) or 256 rooms a room that grows takes the place
                  of those used longest ago, if nobody used them for 7 days. It speaks plain
                  ws://, which the desktop app uses. Given a certificate chain and its private
                  key (PEM) it also serves wss:// on --tls-listen (default: the next port), which
                  a browser on an HTTPS page needs; both reach the same rooms.
                  With --access-token-file, only who has the token in that file (16 to 256
                  characters) can share a project here; joining one needs none. One address
                  may have --per-address-connections (default 64) connections and
                  --per-address-rooms (default 16) projects open; this machine's own aren't
                  counted. Give --behind-proxy when every connection comes through a proxy.
                  --room-max-mib bounds a project's document, and its media, each (at most and
                  by default 512). Every --status-minutes (default 10, 0 for never) it says how
                  many projects and people it has, if that changed
  webhook-secret [--delete]
                  keep the secret `serve` signs webhooks with in the keychain, read from stdin
                  (at least 32 characters; `whsec_<base64>` is decoded); --delete removes it
  plugin pack <folder> --out <file> [--sign <key file>]
                  build a .ncraft-plugin from a folder: the same files always give the same
                  bytes and digest. Nothing in the folder runs; dot-files are left out.
                  --sign signs it with a key file kept outside the folder
  plugin key new <file> --id <key-id>
                  write a new signing key file (never replaces one); keep it secret
  plugin key trust <file> [--provenance <note>]
                  print the entry that trusts the key, to add to a trust.json's keys
  plugin inventory <folder>
                  print the canonical inventory and digest a package of the folder would have
  plugin lint <file> [--trust <trust.json>]
                  check a package as installing, granting and enabling it would; only keys in
                  the trust file are trusted. Nothing is installed or run
  plugin try <file> <registration> [--input <name>=<text>]... [--model <id>]
             [--param <name>=<json>]... [--replies <replies.json>]
                  run one registration as the app would, with no key and no network: a text
                  action on the inputs, or a provider template through the real broker, each
                  request answered by the next scripted reply ([{status, json|text, headers?}])
  providers [list]
                  list the model providers and whether each can run (reads the keychain)
  providers test [all|provider-id]
                  check credentials with the same free checks as the API keys dialog.
                  Reports unsupported checks as unverifiable; never submits generation
  comfy servers [name] [--test]
                  list configured ComfyUI servers; --test reads node lists and server health
  comfy import <workflow.json> --out <new.ncraft> [--project <source.ncraft>]
        [--canvas <id>] [--server <name>] [--title <title>] [--param <node.input>]...
                  import API/UI workflow JSON through the engine and save a new project;
                  requires a configured server. Never replaces an existing output or source
  --version, -V   print the version, commit and build date
  --help, -h      print this help

Add --json to commands, inspect, quote, run, batch, comfy, plugin and providers for machine-readable output.
See docs/cli.md for named values, CSV limits, spending policy and streaming storage.
";

/// 16 random bytes from the standard library's per-process random hasher keys and a counter:
/// unique ids without another dependency. Not for secrets.
fn random_bytes() -> impl FnMut() -> [u8; 16] {
    let (a, b) = (RandomState::new(), RandomState::new());
    let mut counter: u64 = 0;
    move || {
        counter = counter.wrapping_add(1);
        let mut out = [0u8; 16];
        let (hi, lo) = out.split_at_mut(8);
        hi.copy_from_slice(&a.hash_one(counter).to_le_bytes());
        lo.copy_from_slice(&b.hash_one(counter).to_le_bytes());
        out
    }
}

/// Serves `server` on stdio until the client closes it.
fn serve_stdio(server: &mut McpServer) -> ExitCode {
    // Stdout carries the protocol only; diagnostics go to stderr.
    match serve(server, &mut std::io::stdin().lock(), &mut std::io::stdout().lock()) {
        ServeEnd::Closed => ExitCode::SUCCESS,
        ServeEnd::Io(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The token file the app writes: `control/control.json` in its settings folder.
fn default_token_file() -> Option<std::path::PathBuf> {
    // Resolved only: the CLI must not create, probe or repair the app's settings folder.
    nodecraft_engine::settings::settings_dir().map(|dir| dir.join("control").join("control.json"))
}

/// Serves `server` over stdio, or over HTTP when `listen` names an address.
fn serve_mcp(server: &mut McpServer, listen: Option<std::net::SocketAddr>) -> ExitCode {
    match listen {
        Some(addr) => mcp_http::serve(server, addr),
        None => serve_stdio(server),
    }
}

/// `mcp`'s options: `--bridge [token-file]` and `--listen [address]`, in either order.
#[derive(Debug, Default, PartialEq)]
struct McpArgs {
    bridge: Option<Option<String>>,
    listen: Option<std::net::SocketAddr>,
}

fn mcp_args(args: &[String]) -> Result<McpArgs, String> {
    let mut out = McpArgs::default();
    let mut rest = args.iter().peekable();
    while let Some(arg) = rest.next() {
        let value = rest.next_if(|next| !next.starts_with("--")).cloned();
        match arg.as_str() {
            "--bridge" if out.bridge.is_none() => out.bridge = Some(value),
            "--listen" if out.listen.is_none() => out.listen = Some(mcp_http::listen_addr(value.as_deref())?),
            "--bridge" | "--listen" => return Err(format!("`{arg}` is given twice")),
            _ => return Err("`mcp` takes only `--bridge [token-file]` and `--listen [address]`".into()),
        }
    }
    Ok(out)
}

fn bridge(token_file: Option<&str>, listen: Option<std::net::SocketAddr>) -> ExitCode {
    let Some(path) = token_file.map(std::path::PathBuf::from).or_else(default_token_file) else {
        eprintln!("error: no settings folder to find the app's control token in; pass the token file");
        return ExitCode::FAILURE;
    };
    let client = match nodecraft_automation::control::Client::from_token_file(&path) {
        Ok(client) => client,
        Err(e) => {
            eprintln!("error: {}", e.message);
            return ExitCode::FAILURE;
        }
    };
    serve_mcp(&mut McpServer::bridge(client, Box::new(random_bytes())), listen)
}

fn mcp(listen: Option<std::net::SocketAddr>) -> ExitCode {
    let mut new_id = random_bytes();
    let session = nodecraft_automation::blank_session(ProjectId::from_bytes(new_id()), CanvasId::from_bytes(new_id()));
    let mut services = Services::default();
    let estimates = estimates::optional_setup(&mut services, || {
        providers::keychain_maker(nodecraft_engine::settings::peek().providers).map(|maker| Box::new(maker) as Box<quote::Maker<'static>>)
    });
    let mut session = match session.and_then(|s| register_key_service(&mut services, Arc::new(KeyringStore)).map(|()| s)) {
        Ok(s) => s.with_services(services),
        Err(e) => {
            eprintln!("error: {}", e.message);
            return ExitCode::FAILURE;
        }
    };
    // The app's technique library (#96), for agents to list and place from. Agents never change
    // it, so the CLI only reads the file; nothing is created when the app has no library yet.
    if let Some(dir) = nodecraft_engine::settings::settings_dir()
        && let Err(e) = nodecraft_engine::library::install(&mut session, Box::new(nodecraft_engine::library::FileLibrary::new(dir.join("library"))))
    {
        eprintln!("warning: the technique library is unavailable: {}", e.message);
    }
    // The app's Elements library (#552), for agents to list and place from.
    if let Some(dir) = nodecraft_engine::settings::settings_dir() {
        nodecraft_engine::element_library::install(&mut session, std::rc::Rc::new(nodecraft_engine::element_library::FileElements::new(dir.join("elements"))));
    }
    // The app's My library (#96), for agents to list and place from; only a person saves to it.
    if let Some(dir) = nodecraft_engine::settings::settings_dir() {
        nodecraft_engine::asset_library::install(&mut session, std::rc::Rc::new(nodecraft_engine::asset_library::FileAssetLibrary::new(dir.join("assets"))));
    }
    // The app's shader library (#90), for agents to list and place from.
    if let Some(dir) = nodecraft_engine::settings::settings_dir()
        && let Err(e) = nodecraft_engine::shader_library::install(&mut session, Box::new(nodecraft_engine::shader_library::file_store(dir.join("shaders"))))
    {
        eprintln!("warning: the shader library is unavailable: {}", e.message);
    }
    // The person's agent skills (#168), shared with the app; the folder is made on the first change.
    if let Some(dir) = nodecraft_engine::settings::settings_dir()
        && let Err(e) = nodecraft_engine::skills::install(&mut session, std::rc::Rc::new(nodecraft_engine::skills::FileSkills::new(dir.join("skills"))))
    {
        eprintln!("warning: your skills are unavailable: {}", e.message);
    }
    match estimates {
        Some((runner, maker)) => serve_mcp(&mut McpServer::with_host(estimates::Host::new(session, runner, maker), Box::new(new_id)), listen),
        None => serve_mcp(&mut McpServer::new(session, Box::new(new_id)), listen),
    }
}

/// The options of the read-only commands.
#[derive(Default)]
struct Options {
    json: bool,
    full: bool,
    canvas: Option<String>,
    nodes: Vec<NodeId>,
    /// Run from the nodes on, not with what they need.
    from_here: bool,
    /// Nodes to leave out.
    bypass: Vec<NodeId>,
    out: Option<String>,
    yes: bool,
    estimate: bool,
    ignore_budgets: bool,
    inputs: Vec<String>,
    technique: Option<String>,
    native_assets: bool,
    positional: Vec<String>,
}

impl Options {
    /// `targets` as this command runs them.
    fn cards<'a>(&self, targets: &'a [NodeId]) -> quote::Cards<'a> {
        if self.from_here { quote::Cards::FromHere(targets) } else { quote::Cards::WithUpstream(targets) }
    }
}

/// What one launch's charges are recorded under.
fn session_id() -> String {
    random_bytes()().iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Reads `args`, refusing a flag not in `allowed`.
fn options(args: &[String], allowed: &[&str]) -> Result<Options, String> {
    let mut out = Options::default();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let flag = arg.as_str();
        if flag.starts_with("--") && !allowed.contains(&flag) {
            return Err(format!("unknown option `{flag}`"));
        }
        let mut value = || rest.next().cloned().ok_or_else(|| format!("`{flag}` needs a value"));
        match flag {
            "--json" => out.json = true,
            "--full" => out.full = true,
            "--canvas" if out.canvas.is_some() => return Err("`--canvas` is given twice".into()),
            "--canvas" => out.canvas = Some(value()?),
            "--out" if out.out.is_some() => return Err("`--out` is given twice".into()),
            "--out" => out.out = Some(value()?),
            "--yes" => out.yes = true,
            "--ignore-budgets" => out.ignore_budgets = true,
            "--estimate" => out.estimate = true,
            "--technique" if out.technique.is_some() => return Err("`--technique` is given twice".into()),
            "--technique" => out.technique = Some(value()?),
            "--input" => {
                if out.inputs.len() >= inputs::MAX_BINDINGS {
                    return Err("at most 256 named inputs may be supplied".into());
                }
                out.inputs.push(value()?);
            }
            "--from-here" => out.from_here = true,
            "--node" | "--bypass" => {
                let id = value()?;
                let nodes = if flag == "--node" { &mut out.nodes } else { &mut out.bypass };
                nodes.push(id.parse().map_err(|_| format!("`{id}` isn't a node id (see `inspect`)"))?);
            }
            _ => out.positional.push(arg.clone()),
        }
    }
    Ok(out)
}

/// Prints `value` as JSON or, for people, as `text` renders it.
fn print(json: bool, value: &serde_json::Value, text: impl FnOnce(&serde_json::Value) -> String) -> ExitCode {
    let out = if json {
        match serde_json::to_string_pretty(value) {
            Ok(out) => out + "\n",
            Err(error) => return fail(&format!("can't write JSON: {error}")),
        }
    } else {
        text(value)
    };
    // A closed pipe (`| head`) isn't an error worth a message.
    let _ = std::io::stdout().lock().write_all(out.as_bytes());
    ExitCode::SUCCESS
}

fn fail(message: &str) -> ExitCode {
    let _ = writeln!(std::io::stderr(), "error: {message}");
    ExitCode::FAILURE
}

/// The one project path a command takes.
fn project_arg(command: &str, options: &Options) -> Result<std::path::PathBuf, String> {
    match options.positional.as_slice() {
        [path] => Ok(std::path::PathBuf::from(path)),
        [] => Err(format!("`{command}` needs a project file")),
        _ => Err(format!("`{command}` takes one project file")),
    }
}

fn read_only(command: &str, args: &[String]) -> ExitCode {
    let allowed: &[&str] = match command {
        "commands" => &["--json", "--full"],
        "quote" => &["--json", "--canvas", "--node", "--from-here", "--bypass", "--estimate", "--input", "--technique"],
        "run" => &["--json", "--canvas", "--node", "--from-here", "--bypass", "--out", "--yes", "--ignore-budgets", "--estimate", "--input", "--technique"],
        _ => &["--json"],
    };
    let mut options = match options(args, allowed) {
        Ok(options) => options,
        Err(message) => return fail(&format!("{message}\n\n{USAGE}")),
    };
    options.native_assets = command == "run";
    let mut new_id = random_bytes();
    match command {
        "commands" | "providers" => {
            if !options.positional.is_empty() {
                return fail(&format!("`{command}` takes no arguments\n\n{USAGE}"));
            }
            let session = match nodecraft_automation::blank_session(ProjectId::from_bytes(new_id()), CanvasId::from_bytes(new_id())) {
                Ok(session) => session,
                Err(error) => return fail(&error.message),
            };
            if command == "commands" {
                return print(options.json, &inspect::commands(&session, options.full), |listed| inspect::commands_text(listed, options.full));
            }
            let listed = providers::keychain_maker(nodecraft_engine::settings::peek().providers).and_then(|maker| providers::providers(&session, maker));
            match listed {
                Ok(listed) => print(options.json, &listed, providers::providers_text),
                Err(error) => fail(&error.message),
            }
        }
        _ => {
            let path = match project_arg(command, &options) {
                Ok(path) => path,
                Err(message) => return fail(&format!("{message}\n\n{USAGE}")),
            };
            if command == "run" {
                return run(&path, &options);
            }
            if command == "quote" && options.estimate {
                return estimates::quote(&path, &options);
            }
            if command == "quote" {
                return quote_named(&path, &options);
            }
            let mut session = match project::open(&path) {
                Ok(session) => session,
                Err(error) => return fail(&error.message),
            };
            let session = &mut session;
            if command == "inspect" {
                return match inspect::inspect(session) {
                    Ok(report) => print(options.json, &report, inspect::inspect_text),
                    Err(error) => fail(&error.message),
                };
            }
            fail("unsupported project command")
        }
    }
}

/// `serve`: offers the project's techniques until the process is stopped.
fn serve_command(args: &[String]) -> ExitCode {
    let mut path = None;
    let mut config = serve::Config {
        listen: std::net::SocketAddr::from(([127, 0, 0, 1], 7341)),
        token_file: None,
        policy: serve::Policy { run_timeout: Some(std::time::Duration::from_secs(3600)), ..serve::Policy::default() },
        webhooks: None,
        max_total: None,
        spend: run::Spend::default(),
    };
    let mut ignore_budgets = false;
    let (mut allow, mut allow_private) = (Vec::new(), false);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = |flag: &str| args.next().ok_or_else(|| format!("`{flag}` needs a value"));
        let parsed: Result<(), String> = match arg.as_str() {
            "--listen" => value("--listen")
                .and_then(|v| v.parse().map(|addr| config.listen = addr).map_err(|_| format!("`--listen` takes an address like 127.0.0.1:7341, not `{v}`"))),
            "--token-file" => value("--token-file").map(|v| config.token_file = Some(v.into())),
            "--max-cost" => value("--max-cost").and_then(|v| serve::parse_max_cost(v)).map(|(code, micros)| {
                config.policy.max_cost.insert(code, micros);
            }),
            "--max-total" => value("--max-total").and_then(|v| serve::parse_max_total(v)).map(|total| config.max_total = Some(total)),
            "--run-timeout" => value("--run-timeout").and_then(|v| match v.parse::<u64>() {
                Ok(seconds) if (1..=7 * 24 * 3600).contains(&seconds) => {
                    config.policy.run_timeout = Some(std::time::Duration::from_secs(seconds));
                    Ok(())
                }
                _ => Err(format!("`--run-timeout` takes 1 to 604800 seconds, not `{v}`")),
            }),
            "--ignore-budgets" => {
                ignore_budgets = true;
                Ok(())
            }
            "--allow-unpriced" => {
                config.policy.allow_unpriced = true;
                Ok(())
            }
            "--webhook-allow" => value("--webhook-allow").and_then(|v| serve::parse_webhook_allow(v)).map(|url| allow.push(url)),
            "--webhook-allow-private" => {
                allow_private = true;
                Ok(())
            }
            flag if flag.starts_with("--") => Err(format!("`serve` doesn't take `{flag}`")),
            project if path.is_none() => {
                path = Some(std::path::PathBuf::from(project));
                Ok(())
            }
            _ => Err("`serve` takes one project file".into()),
        };
        if let Err(message) = parsed {
            return fail(&format!("{message}\n\n{USAGE}"));
        }
    }
    let Some(path) = path else { return fail(&format!("`serve` needs a project file\n\n{USAGE}")) };
    if allow.is_empty() && allow_private {
        return fail("`--webhook-allow-private` needs at least one `--webhook-allow`");
    }
    if !allow.is_empty() {
        // Checked now, so a missing secret shows before the first run rather than in its webhook.
        use nodecraft_engine::secrets::SecretStore;
        let store = Arc::new(KeyringStore);
        let present = nodecraft_engine::secrets::Account::new(serve::WEBHOOK_ACCOUNT).and_then(|account| store.get(&account));
        match present {
            Ok(Some(_)) => {}
            Ok(None) => return fail("webhooks need a signing secret: run `nodecraft-cli webhook-secret` first"),
            Err(error) => return fail(&format!("can't read the webhook secret: {error}")),
        }
        config.webhooks = Some(serve::Webhooks::new(allow, allow_private, store));
    }
    config.spend = match run::Spend::saved(ignore_budgets) {
        Ok(spend) => spend,
        Err(error) => return fail(&error.message),
    };
    match serve::start(config, move || serve::load(&path)) {
        Ok(server) => {
            let _ = writeln!(std::io::stderr(), "Serving on http://{}/ (token in {}). Stop with Ctrl-C.", server.addr, server.token_file.display());
            server.exit_on_signal();
            server.wait();
            ExitCode::SUCCESS
        }
        Err(error) => fail(&error.message),
    }
}

/// `relay [--listen <addr>] [--store <folder> …]`: passes shared projects between peers until the
/// process is stopped, keeping its rooms in the folder when given one (#1068).
fn relay_command(args: &[String]) -> ExitCode {
    let RelayArgs { listen, keeping, tls, mut limits, access } = match relay_args(args) {
        Ok(parsed) => parsed,
        Err(message) => return fail(&format!("{message}\n\n{USAGE}")),
    };
    if let Some(file) = access {
        match access_token(&file) {
            Ok(token) => limits.access = Some(token.hash()),
            Err(message) => return fail(&message),
        }
    }
    let tls = match tls.map(|(cert, key, at)| relay::tls::Tls::load(&cert, &key).map(|tls| (tls, at))).transpose() {
        Ok(tls) => tls,
        Err(message) => return fail(&message),
    };
    match relay::start(listen, keeping, tls, limits) {
        Ok(relay) => {
            match relay.secure {
                Some(secure) => {
                    let _ = writeln!(std::io::stderr(), "Relaying on ws://{}/ and wss://{secure}/. Stop with Ctrl-C.", relay.addr);
                }
                None => {
                    let _ = writeln!(std::io::stderr(), "Relaying on ws://{}/. Stop with Ctrl-C.", relay.addr);
                }
            }
            relay.wait();
            ExitCode::SUCCESS
        }
        Err(error) => fail(&error.message),
    }
}

/// The most days a relay keeps a room nobody uses, and the most GiB its store may take.
const MAX_KEEP_DAYS: u64 = 3650;
const MAX_STORE_GIB: u64 = 1 << 20;

/// A relay's certificate chain and key files, and where it serves `wss://` (#1067).
type TlsFiles = (std::path::PathBuf, std::path::PathBuf, std::net::SocketAddr);

/// What `relay` is started with.
struct RelayArgs {
    listen: std::net::SocketAddr,
    keeping: Option<relay::Keeping>,
    tls: Option<TlsFiles>,
    limits: relay::Limits,
    /// The file holding the token to open a project with.
    access: Option<std::path::PathBuf>,
}

/// The token in `file`, which nothing said about it repeats.
fn access_token(file: &std::path::Path) -> Result<nodecraft_sync::AccessToken, String> {
    use std::io::Read as _;
    let mut text = String::new();
    std::fs::File::open(file)
        .and_then(|file| file.take(1024).read_to_string(&mut text))
        .map_err(|_| "the relay can't read its access token file (--access-token-file)".to_owned())?;
    text.trim().parse().map_err(|error: nodecraft_types::Error| format!("the access token file doesn't hold a token: {}", error.message))
}

fn relay_args(args: &[String]) -> Result<RelayArgs, String> {
    let mut limits = relay::Limits::default();
    let mut access = None;
    let mut listen = std::net::SocketAddr::from(([127, 0, 0, 1], 7342));
    let (mut dir, mut keep_days, mut max_gib) = (None, None, None);
    let (mut cert, mut key, mut tls_listen) = (None, None, None);
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        if flag == "--behind-proxy" {
            limits.behind_proxy = true;
            continue;
        }
        let Some(value) = rest.next() else { return Err(format!("`{flag}` needs a value")) };
        let count = |most: u64| match value.parse::<u64>() {
            Ok(n) if n <= most => Ok(n),
            _ => Err(format!("`{flag}` takes a whole number up to {most}, not `{value}`")),
        };
        let number = |most: u64| match value.parse::<u64>() {
            Ok(n) if (1..=most).contains(&n) => Ok(n),
            _ => Err(format!("`{flag}` takes a whole number from 1 to {most}, not `{value}`")),
        };
        match flag.as_str() {
            "--listen" => listen = value.parse().map_err(|_| format!("`--listen` takes an address like 127.0.0.1:7342, not `{value}`"))?,
            "--store" if !value.is_empty() => dir = Some(std::path::PathBuf::from(value)),
            "--keep-days" => keep_days = Some(number(MAX_KEEP_DAYS)?),
            "--store-max-gib" => max_gib = Some(number(MAX_STORE_GIB)?),
            "--access-token-file" if !value.is_empty() => access = Some(std::path::PathBuf::from(value)),
            "--per-address-connections" => limits.per_address_connections = usize::try_from(number(256)?).unwrap_or(256),
            "--per-address-rooms" => limits.per_address_rooms = usize::try_from(number(64)?).unwrap_or(64),
            "--room-max-mib" => limits.room_bytes = Some(usize::try_from(number(512)?).unwrap_or(512).saturating_mul(1 << 20)),
            "--status-minutes" => {
                let minutes = count(24 * 60)?;
                limits.status = (minutes > 0).then(|| std::time::Duration::from_secs(minutes.saturating_mul(60)));
            }
            "--tls-cert" if !value.is_empty() => cert = Some(std::path::PathBuf::from(value)),
            "--tls-key" if !value.is_empty() => key = Some(std::path::PathBuf::from(value)),
            "--tls-listen" => {
                tls_listen =
                    Some(value.parse::<std::net::SocketAddr>().map_err(|_| format!("`--tls-listen` takes an address like 127.0.0.1:7343, not `{value}`"))?);
            }
            _ => {
                return Err(
                    "`relay` takes `--listen <addr>`, `--store <folder>`, `--keep-days <n>`, `--store-max-gib <n>`, `--tls-cert <file>`, `--tls-key <file>`, `--tls-listen <addr>`, `--access-token-file <file>`, `--per-address-connections <n>`, `--per-address-rooms <n>`, `--room-max-mib <n>`, `--status-minutes <n>` and `--behind-proxy`"
                        .into(),
                );
            }
        }
    }
    let tls = match (cert, key) {
        // The secure address is the plain one's next port unless given; port 0 picks a free one.
        (Some(cert), Some(key)) => {
            let next = match listen.port() {
                0 => Some(0),
                port => port.checked_add(1),
            };
            let at = match (tls_listen, next) {
                (Some(at), _) => at,
                (None, Some(port)) => std::net::SocketAddr::new(listen.ip(), port),
                (None, None) => return Err("`--listen` is on the last port: give `--tls-listen <addr>` for wss://".into()),
            };
            if at == listen && listen.port() != 0 {
                return Err("`--tls-listen` must be another address than `--listen`".into());
            }
            Some((cert, key, at))
        }
        (None, None) if tls_listen.is_none() => None,
        (None, None) => return Err("`--tls-listen` needs `--tls-cert` and `--tls-key`".into()),
        _ => return Err("`--tls-cert` and `--tls-key` go together".into()),
    };
    let Some(dir) = dir else {
        return if keep_days.is_some() || max_gib.is_some() {
            Err("`--keep-days` and `--store-max-gib` need `--store <folder>`".into())
        } else {
            Ok(RelayArgs { listen, keeping: None, tls, limits, access })
        };
    };
    let keep = keep_days.unwrap_or(30).saturating_mul(24 * 3600);
    let max_bytes = max_gib.unwrap_or(8).saturating_mul(1 << 30);
    Ok(RelayArgs { listen, keeping: Some(relay::Keeping { dir, keep, max_bytes }), tls, limits, access })
}

/// `webhook-secret [--delete]`: keeps `serve`'s webhook signing secret, read from stdin, in the
/// keychain, or removes it. The secret is never printed.
fn webhook_secret(args: &[String]) -> ExitCode {
    use nodecraft_engine::secrets::{Account, Secret, SecretStore};
    use std::io::Read;
    let account = match Account::new(serve::WEBHOOK_ACCOUNT) {
        Ok(account) => account,
        Err(error) => return fail(&error.to_string()),
    };
    match args {
        [] => {}
        [flag] if flag == "--delete" => {
            return match KeyringStore.delete(&account) {
                Ok(true) => {
                    let _ = writeln!(std::io::stderr(), "Removed the webhook secret.");
                    ExitCode::SUCCESS
                }
                Ok(false) => {
                    let _ = writeln!(std::io::stderr(), "No webhook secret was set.");
                    ExitCode::SUCCESS
                }
                Err(error) => fail(&error.to_string()),
            };
        }
        _ => return fail(&format!("`webhook-secret` takes only `--delete`\n\n{USAGE}")),
    }
    let mut text = String::new();
    // A little more than the longest secret, so an over-long one is refused rather than cut.
    if std::io::stdin().take(4096).read_to_string(&mut text).is_err() {
        return fail("the secret on stdin isn't text");
    }
    let secret = match Secret::new(&text) {
        Ok(secret) => secret,
        Err(error) => return fail(&error.to_string()),
    };
    if let Err(error) = serve::webhook_key(secret.expose()) {
        return fail(&error);
    }
    match KeyringStore.set(&account, &secret) {
        Ok(()) => {
            let _ = writeln!(std::io::stderr(), "Saved the webhook secret in the keychain; running servers use it from their next delivery.");
            ExitCode::SUCCESS
        }
        Err(error) => fail(&error.to_string()),
    }
}

/// `run`: quotes, runs once the price is agreed to, then exports the results.
fn run(path: &std::path::Path, options: &Options) -> ExitCode {
    let mut services = Services::default();
    let spend = match run::Spend::saved(options.ignore_budgets) {
        Ok(spend) => spend,
        Err(error) => return fail(&error.message),
    };
    // A sound that streams says how much has arrived (#1070), on stderr: stdout is the report.
    let progress: run::Progress = Box::new(|line| {
        let _ = writeln!(std::io::stderr(), "{line}");
    });
    let mut runner = match run::Runner::with_progress(&mut services, format!("cli-{}", session_id()), &spend, progress) {
        Ok(runner) => runner,
        Err(error) => return fail(&error.message),
    };
    let (mut session, canvas, wanted) = match inputs::open_session(path, options, services) {
        Ok(opened) => opened,
        Err(error) => return fail(&error.message),
    };
    let session = &mut session;
    // Checked before anything runs, so a typo costs nothing.
    let out = match options.out.as_deref().map(|out| run::out_folder(std::path::Path::new(out))).transpose() {
        Ok(out) => out,
        Err(error) => return fail(&error.message),
    };
    let done: Result<serde_json::Value, nodecraft_types::Error> = (|| {
        let targets = quote::targets(session, canvas, &wanted)?;
        let targets = options.cards(&targets);
        let mut maker = providers::keychain_maker(nodecraft_engine::settings::peek().providers)?;
        quote::prepare(session, canvas, targets, &mut maker)?;
        runner.install(session);
        let estimate = options.estimate.then(|| estimates::for_targets(&mut runner, session, canvas, targets)).transpose()?;
        let quoted = quote::quote(session, canvas, targets)?;
        // Without `--yes` too: what is agreed to next is this.
        runner.warn(&quoted);
        let ran = runner.run_within(session, canvas, targets, &quoted, run::Consent { spend: options.yes }, None)?;
        // First: these have no other copy, whatever happens to the rest.
        let held = run::keep(session, canvas, &ran.held, out.as_deref());
        let results = match &out {
            Some(out) => run::export(session, canvas, &ran.made(), out)?,
            None => Vec::new(),
        };
        let mut report = serde_json::json!({"status": ran.status(&results), "quote": quoted, "steps": ran.steps, "results": results, "held": held});
        if let Some(estimate) = estimate {
            report["estimate"] = estimate;
        }
        Ok(report)
    })();
    match done {
        Ok(report) => {
            let failed = report["status"] != "done";
            let printed = print(options.json, &report, run::report_text);
            if failed { ExitCode::FAILURE } else { printed }
        }
        Err(error) => fail(&error.message),
    }
}

/// Named values use the same preparation for pure quotes and actual runs.
fn quote_named(path: &std::path::Path, options: &Options) -> ExitCode {
    let result = (|| {
        let (mut session, canvas, wanted) = inputs::open_session(path, options, Services::default())?;
        let targets = quote::targets(&session, canvas, &wanted)?;
        let targets = options.cards(&targets);
        let mut maker = providers::keychain_maker(nodecraft_engine::settings::peek().providers)?;
        quote::prepare(&mut session, canvas, targets, &mut maker)?;
        run::show_caps(&mut session);
        let quoted = quote::quote(&mut session, canvas, targets)?;
        Ok::<_, nodecraft_types::Error>(print(options.json, &quoted, |value| quote::quote_text(&session, canvas, value)))
    })();
    match result {
        Ok(code) => code,
        Err(error) => fail(&error.message),
    }
}

fn main() -> ExitCode {
    let args =
        match std::env::args_os().skip(1).enumerate().map(|(index, arg)| arg.into_string().map_err(|_| index.saturating_add(1))).collect::<Result<Vec<_>, _>>()
        {
            Ok(args) => args,
            Err(index) => {
                eprintln!("error: argument {index} must be valid UTF-8");
                return ExitCode::FAILURE;
            }
        };
    // Characters no font of the project has draw with this computer's own fonts, as in the app;
    // NODECRAFT_SYSTEM_FONTS=0 leaves them out.
    nodecraft_engine::text_fonts::enable(true);
    match args.first().map(String::as_str) {
        Some("--version" | "-V" | "version") => {
            println!("nodecraft-cli {}", nodecraft_engine::build_info::long_version());
            ExitCode::SUCCESS
        }
        Some("control") if args.len() == 1 => control::run(),
        Some("control") => {
            let _ = writeln!(std::io::stderr(), "error: `control` takes no options\n\n{USAGE}");
            ExitCode::FAILURE
        }
        Some("mcp") => match mcp_args(args.get(1..).unwrap_or_default()) {
            Ok(McpArgs { bridge: None, listen }) => mcp(listen),
            Ok(McpArgs { bridge: Some(path), listen }) => bridge(path.as_deref(), listen),
            Err(e) => {
                eprintln!("error: {e}\n\n{USAGE}");
                ExitCode::FAILURE
            }
        },
        Some("serve") => serve_command(args.get(1..).unwrap_or_default()),
        Some("batch") => batch::command(args.get(1..).unwrap_or_default()),
        Some("comfy") => comfy::command(args.get(1..).unwrap_or_default()),
        Some("relay") => relay_command(args.get(1..).unwrap_or_default()),
        Some("webhook-secret") => webhook_secret(args.get(1..).unwrap_or_default()),
        Some("plugin") => match plugin::command(args.get(1..).unwrap_or_default()) {
            Ok(out) => {
                let _ = std::io::stdout().lock().write_all(out.as_bytes());
                ExitCode::SUCCESS
            }
            Err(message) => fail(&message),
        },
        Some("providers") => providers::command(args.get(1..).unwrap_or_default()),
        Some(command @ ("commands" | "inspect" | "quote" | "run")) => read_only(command, args.get(1..).unwrap_or_default()),
        Some("--help" | "-h" | "help") | None => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("error: unknown command `{other}`\n\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}
