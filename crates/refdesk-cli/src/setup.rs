//! `refdesk setup`: connect AI clients to `refdesk serve`, and tell them when to use it.
//! Planning only reads; [`apply`] makes the changes, so a dry run prints exactly what would run.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use serde_json::{Map, Value, json};

const START: &str = "<!-- refdesk:start -->";
const END: &str = "<!-- refdesk:end -->";

/// What the agent is told. Without it, agents often forget the server is there.
pub const RULE: &str = "\
Before answering a question about a library, framework or API, or writing code that uses one,
search the local documentation with the `refdesk` MCP server: start with `search_docs`, then
`get_chunk` or `get_document` for the full text. Prefer what it returns over memory. If it has
nothing relevant, say so and continue as usual.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Client {
    Claude,
    Codex,
    Vscode,
    Cursor,
}

impl Client {
    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Vscode => "VS Code",
            Self::Cursor => "Cursor",
        }
    }

    /// The client's command-line program, if setup goes through one.
    fn program(self) -> Option<&'static str> {
        match self {
            Self::Claude => Some("claude"),
            Self::Codex => Some("codex"),
            Self::Vscode => Some("code"),
            Self::Cursor => None,
        }
    }

    /// Whether the rule has to be pasted by hand: these keep user rules in their own settings.
    pub fn needs_paste(self) -> bool {
        matches!(self, Self::Vscode | Self::Cursor)
    }
}

/// Where things live on this machine, and the server command to register.
pub struct Env {
    pub home: PathBuf,
    pub claude_dir: PathBuf,
    pub codex_dir: PathBuf,
    pub vscode_dir: PathBuf,
    pub path: std::ffi::OsString,
    /// `refdesk serve` as an absolute path: GUI clients often don't share the shell's PATH.
    pub exe: String,
    pub args: Vec<String>,
}

impl Env {
    pub fn detect(data_dir: Option<&Path>) -> Result<Self> {
        let home = std::env::home_dir().context("cannot find the home directory")?;
        let dir = |var: &str, default: &str| {
            std::env::var_os(var)
                .filter(|v| !v.is_empty())
                .map_or_else(|| home.join(default), PathBuf::from)
        };
        let vscode_dir = if cfg!(windows) {
            dir("APPDATA", "AppData/Roaming")
        } else if cfg!(target_os = "macos") {
            home.join("Library/Application Support")
        } else {
            dir("XDG_CONFIG_HOME", ".config")
        }
        .join("Code/User");
        let mut args = Vec::new();
        if let Some(d) = data_dir {
            args.extend(["--data-dir".into(), utf8(&std::path::absolute(d)?)?]);
        }
        args.push("serve".into());
        Ok(Self {
            claude_dir: dir("CLAUDE_CONFIG_DIR", ".claude"),
            codex_dir: dir("CODEX_HOME", ".codex"),
            vscode_dir,
            path: std::env::var_os("PATH").unwrap_or_default(),
            exe: utf8(&std::env::current_exe()?)?,
            args,
            home,
        })
    }

    /// Windows needs the extension: `codex` and `code` are `.cmd` shims there, and
    /// `Command::new("codex")` only ever finds `codex.exe`.
    fn find(&self, program: &str) -> Option<PathBuf> {
        let names = if cfg!(windows) {
            vec![format!("{program}.exe"), format!("{program}.cmd")]
        } else {
            vec![program.to_string()]
        };
        std::env::split_paths(&self.path)
            .filter(|d| d.is_absolute()) // never run a program from the current directory
            .flat_map(|d| names.iter().map(move |n| d.join(n)).collect::<Vec<_>>())
            .find(|p| p.is_file())
    }

    pub fn installed(&self, client: Client) -> bool {
        match client.program() {
            Some(p) => self.find(p).is_some(),
            None => self.home.join(".cursor").is_dir(),
        }
    }
}

fn utf8(p: &Path) -> Result<String> {
    p.to_str()
        .map(str::to_string)
        .with_context(|| format!("{} is not valid UTF-8", p.display()))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Run {
        program: PathBuf,
        args: Vec<String>,
    },
    Write {
        path: PathBuf,
        content: String,
        what: &'static str,
    },
    /// Nothing to do.
    Done(&'static str),
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Run { program, args } => {
                write!(f, "run    {}", quote(&program.display().to_string()))?;
                args.iter().try_for_each(|a| write!(f, " {}", quote(a)))
            }
            Self::Write { path, what, .. } => write!(f, "write  {}: {what}", path.display()),
            Self::Done(what) => write!(f, "ok     {what}"),
        }
    }
}

/// For display only: commands run from an argument list, never through a shell string.
fn quote(s: &str) -> String {
    if s.contains([' ', '"', '{']) {
        format!("'{s}'")
    } else {
        s.to_string()
    }
}

const REGISTERED: &str = "MCP server already registered";

/// The steps that connect `client`. Reads files and asks the client's CLI, but changes nothing.
pub fn plan(client: Client, env: &Env) -> Result<Vec<Step>> {
    let mut steps = vec![server_step(client, env)?];
    let rule = match client {
        Client::Claude => Some(env.claude_dir.join("rules").join("refdesk.md")),
        // Codex reads the override file instead of AGENTS.md when there is one.
        Client::Codex => Some(
            Some(env.codex_dir.join("AGENTS.override.md"))
                .filter(|p| p.is_file())
                .unwrap_or_else(|| env.codex_dir.join("AGENTS.md")),
        ),
        Client::Vscode | Client::Cursor => None,
    };
    if let Some(path) = rule {
        let old = read(&path)?;
        let new = with_block(&old).with_context(|| path.display().to_string())?;
        steps.push(if new == old {
            Step::Done("rule already there")
        } else {
            Step::Write {
                path,
                content: new,
                what: "tell the agent to search RefDesk first",
            }
        });
    }
    Ok(steps)
}

fn server_step(client: Client, env: &Env) -> Result<Step> {
    if client == Client::Cursor {
        let path = env.home.join(".cursor").join("mcp.json");
        let merged = cursor_config(&read(&path)?, env)
            .with_context(|| format!("{} was left unchanged", path.display()))?;
        return Ok(match merged {
            None => Step::Done(REGISTERED),
            Some(content) => Step::Write {
                path,
                content,
                what: "add the refdesk MCP server",
            },
        });
    }
    let program = client
        .program()
        .and_then(|p| env.find(p))
        .with_context(|| format!("{} was not found", client.label()))?;
    let registered = match client {
        // ponytail: a text search, because VS Code allows comments in this file. Only the
        // default profile is checked.
        Client::Vscode => read(&env.vscode_dir.join("mcp.json"))?.contains("\"refdesk\""),
        // From the home directory: Claude Code also reports servers of the current project,
        // and one registered for a single project shouldn't stop the user-wide setup.
        _ => run(&program, &["mcp", "get", "refdesk"], &env.home)?
            .status
            .success(),
    };
    if registered {
        return Ok(Step::Done(REGISTERED));
    }
    let mut args: Vec<String> = match client {
        Client::Vscode => {
            let server = json!({"name": "refdesk", "command": env.exe, "args": env.args});
            return Ok(Step::Run {
                program,
                args: vec!["--add-mcp".into(), server.to_string()],
            });
        }
        Client::Claude => ["mcp", "add", "--scope", "user", "refdesk", "--"]
            .map(String::from)
            .into(),
        _ => ["mcp", "add", "refdesk", "--"].map(String::from).into(),
    };
    args.push(env.exe.clone());
    args.extend(env.args.iter().cloned());
    Ok(Step::Run { program, args })
}

/// Cursor's `mcp.json` with our server added, or `None` when it already has one.
fn cursor_config(text: &str, env: &Env) -> Result<Option<String>> {
    let text = text.trim_start_matches('\u{feff}'); // some Windows editors write a BOM
    let mut root: Value = if text.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(text).context("not valid JSON")?
    };
    let servers = root
        .as_object_mut()
        .context("not a JSON object")?
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .context("\"mcpServers\" is not a JSON object")?;
    if servers.contains_key("refdesk") {
        return Ok(None);
    }
    servers.insert(
        "refdesk".into(),
        json!({"type": "stdio", "command": env.exe, "args": env.args}),
    );
    Ok(Some(serde_json::to_string_pretty(&root)? + "\n"))
}

/// `text` with our marked block added, or brought up to date. Everything else is kept as it is.
fn with_block(text: &str) -> Result<String> {
    let block = format!("{START}\n{RULE}\n{END}");
    match (text.find(START), text.find(END)) {
        (None, None) if text.trim().is_empty() => Ok(block + "\n"),
        (None, None) => Ok(format!("{}\n\n{block}\n", text.trim_end())),
        (Some(a), Some(b)) if a < b => {
            let (old, end) = (&text[a..b + END.len()], b + END.len());
            if old.replace("\r\n", "\n") == block {
                return Ok(text.to_string());
            }
            Ok(format!("{}{block}{}", &text[..a], &text[end..]))
        }
        _ => bail!("damaged refdesk block: remove its {START} or {END} line, then retry"),
    }
}

/// A missing file reads as empty; any other error stops us from overwriting it.
fn read(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Ok(s) => Ok(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

fn run<S: AsRef<std::ffi::OsStr>>(program: &Path, args: &[S], cwd: &Path) -> Result<Output> {
    Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("cannot run {}", program.display()))
}

pub fn apply(step: &Step, env: &Env) -> Result<()> {
    match step {
        Step::Done(_) => Ok(()),
        Step::Run { program, args } => {
            let out = run(program, args, &env.home)?;
            if !out.status.success() {
                let text = [out.stderr, out.stdout].concat();
                bail!("{}", String::from_utf8_lossy(&text).trim());
            }
            Ok(())
        }
        Step::Write { path, content, .. } => {
            write_atomic(path, content).with_context(|| format!("cannot write {}", path.display()))
        }
    }
}

/// Write beside the file, then rename over it, so it is never half-written. Follows a symlink
/// to the real file, and keeps its permissions: `mcp.json` may hold other servers' keys.
fn write_atomic(path: &Path, content: &str) -> Result<()> {
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let dir = path.parent().context("no parent directory")?;
    std::fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(content.as_bytes())?;
    tmp.as_file().sync_all()?;
    if let Ok(meta) = std::fs::metadata(&path) {
        std::fs::set_permissions(tmp.path(), meta.permissions())?;
    }
    tmp.persist(&path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A home with Cursor installed and no CLI on PATH.
    fn env() -> (tempfile::TempDir, Env) {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_path_buf();
        std::fs::create_dir(home.join(".cursor")).unwrap();
        let env = Env {
            claude_dir: home.join(".claude"),
            codex_dir: home.join(".codex"),
            vscode_dir: home.join("Code/User"),
            path: home.join("bin").into(),
            exe: "/opt/my tools/refdesk".into(),
            args: vec!["serve".into()],
            home,
        };
        (dir, env)
    }

    /// A client CLI that knows no `refdesk` server until `mcp add` runs, and logs that call.
    fn stub(env: &Env, name: &str) {
        let bin = env.home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        if cfg!(windows) {
            let text = "@echo off\r\nif not %1==mcp goto log\r\nif \"%2\"==\"get\" (if exist \"%~dp0%~n0.log\" (exit /b 0) else (exit /b 1))\r\n:log\r\necho %*>\"%~dp0%~n0.log\"\r\n";
            std::fs::write(bin.join(format!("{name}.cmd")), text).unwrap();
        } else {
            let p = bin.join(name);
            let text = "#!/bin/sh\nif [ \"$2\" = get ]; then [ -f \"$0.log\" ]; exit; fi\necho \"$@\" > \"$0.log\"\n";
            std::fs::write(&p, text).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
    }

    fn apply_all(client: Client, env: &Env) {
        for s in plan(client, env).unwrap() {
            apply(&s, env).unwrap();
        }
    }

    fn all_done(client: Client, env: &Env) -> bool {
        let steps = plan(client, env).unwrap();
        steps.iter().all(|s| matches!(s, Step::Done(_)))
    }

    #[test]
    fn cli_clients_get_the_exact_command_once() {
        let (_dir, env) = env();
        for (client, name) in [(Client::Claude, "claude"), (Client::Codex, "codex")] {
            assert!(!env.installed(client));
            stub(&env, name);
            assert!(env.installed(client));
            let Step::Run { args, .. } = &plan(client, &env).unwrap()[0] else {
                panic!("expected a command");
            };
            let want = match client {
                Client::Claude => "mcp add --scope user refdesk -- /opt/my tools/refdesk serve",
                _ => "mcp add refdesk -- /opt/my tools/refdesk serve",
            };
            assert_eq!(args.join(" "), want);
            apply_all(client, &env);
            let log = std::fs::read_to_string(env.home.join(format!("bin/{name}.log"))).unwrap();
            assert!(log.starts_with("mcp add"), "{log}");
            assert!(all_done(client, &env), "a second run changes nothing");
        }
        let rule =
            std::fs::read_to_string(env.claude_dir.join("rules").join("refdesk.md")).unwrap();
        assert!(rule.contains("search_docs"));
    }

    #[test]
    fn vscode_gets_json_and_an_existing_server_is_kept() {
        let (_dir, env) = env();
        stub(&env, "code");
        let Step::Run { args, .. } = &plan(Client::Vscode, &env).unwrap()[0] else {
            panic!("expected a command");
        };
        assert_eq!(args[0], "--add-mcp");
        let v: Value = serde_json::from_str(&args[1]).unwrap();
        assert_eq!(v["command"], "/opt/my tools/refdesk");
        // Through the shim too: on Windows, quotes in a `.cmd` argument are easy to lose.
        apply_all(Client::Vscode, &env);
        let log = std::fs::read_to_string(env.home.join("bin/code.log")).unwrap();
        assert!(log.contains("refdesk") && log.contains("serve"), "{log}");
        std::fs::create_dir_all(&env.vscode_dir).unwrap();
        let text = "{ // mine\n \"servers\": {\"refdesk\": {}} }";
        std::fs::write(env.vscode_dir.join("mcp.json"), text).unwrap();
        assert!(all_done(Client::Vscode, &env));
    }

    #[test]
    fn cursor_keeps_other_servers_and_refuses_bad_json() {
        let (_dir, env) = env();
        let path = env.home.join(".cursor").join("mcp.json");
        apply_all(Client::Cursor, &env); // no file yet
        assert!(all_done(Client::Cursor, &env));

        let mine = "\u{feff}".to_string()
            + r#"{"z": 1, "mcpServers": {"other": {"command": "x"}}, "a": 2}"#;
        std::fs::write(&path, mine).unwrap();
        apply_all(Client::Cursor, &env);
        let text = std::fs::read_to_string(&path).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["mcpServers"]["other"]["command"], "x");
        assert_eq!(v["mcpServers"]["refdesk"]["args"], json!(["serve"]));
        let (z, a) = (text.find("\"z\"").unwrap(), text.find("\"a\"").unwrap());
        assert!(z < a, "key order is kept: {text}");

        for bad in ["{ not json", "[]", r#"{"mcpServers": []}"#] {
            std::fs::write(&path, bad).unwrap();
            assert!(plan(Client::Cursor, &env).is_err(), "{bad}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), bad);
        }
    }

    #[test]
    fn the_rule_block_leaves_other_text_alone() {
        let mine = "# My rules\r\n\r\nBe brief.\r\n";
        let added = with_block(mine).unwrap();
        assert!(added.starts_with("# My rules\r\n\r\nBe brief."));
        assert_eq!(with_block(&added).unwrap(), added);
        let old = format!("before\n{START}\nold wording\n{END}\nafter\n");
        let updated = with_block(&old).unwrap();
        assert!(updated.starts_with("before\n") && updated.ends_with("\nafter\n"));
        assert!(updated.contains(RULE) && !updated.contains("old wording"));
        assert!(with_block(&format!("{START}\nno end")).is_err());
        assert!(with_block(&format!("{END}\n{START}")).is_err());
    }

    #[test]
    fn codex_override_file_is_used_when_present() {
        let (_dir, env) = env();
        stub(&env, "codex");
        std::fs::create_dir_all(&env.codex_dir).unwrap();
        std::fs::write(env.codex_dir.join("AGENTS.override.md"), "mine\n").unwrap();
        apply_all(Client::Codex, &env);
        assert!(!env.codex_dir.join("AGENTS.md").exists());
        let text = std::fs::read_to_string(env.codex_dir.join("AGENTS.override.md")).unwrap();
        assert!(text.starts_with("mine\n") && text.contains(START));
    }
}
