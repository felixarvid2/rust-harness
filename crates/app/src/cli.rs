//! Loriner without a window, for scripts and other machines.

use std::{
    io::{IsTerminal, Read, Write},
    path::PathBuf,
};

use loriner_core::{
    accounts::{self, Account, Status, Step},
    choose,
    config::{Config, KeyFrom, Keys},
    engine::{self, Choice},
    event::{self, Command, Event, StepStatus},
    mail,
    permission::Mode,
    session::{self, Session},
    words::{swedish, tr},
};
use tokio::sync::mpsc;

use crate::{cli_agents, cli_groups};

const HELP_SV: &str = "\
loriner – AI-agent för Linux

  loriner [MAPP]                     öppna appen, i en mapp om den anges
  loriner run [VAL] \"fråga\"          svara i terminalen (läser också från en pipe)
      -m, --model LEVERANTÖR/MODELL   t.ex. deepseek/deepseek-v4-pro, claude, claude/opus, codex, system
      -C, --cd MAPP                   mappen att arbeta i
      -c, --continue                  fortsätt mappens senaste samtal
          --mode ask|edits|auto|plan  vad som får göras utan att fråga (ask)
          --effort low|medium|high|max
      -q, --quiet                     bara svaret, inget om verktygen
  loriner find ORD …                 sök i alla samtal
  loriner agents …                   självständiga agenter: se `loriner agents help`
  loriner groups …                   agenter som arbetar tillsammans: se `loriner groups help`
  loriner models [LEVERANTÖR]        leverantörer, eller en leverantörs modeller
  loriner key LEVERANTÖR             spara en API-nyckel (läses från terminalen eller en pipe)
  loriner login claude|codex|google  logga in i webbläsaren
  loriner logout claude|codex|google
  loriner mail [add|remove ADRESS]   Gmail åt agenterna: visa, anslut (läser ett applösenord), koppla från
  loriner status                     konton och nycklar
";

const HELP_EN: &str = "\
loriner – an AI agent for Linux

  loriner [FOLDER]                   open the app, in a folder if one is given
  loriner run [OPTIONS] \"question\"   answer in the terminal (reads from a pipe too)
      -m, --model PROVIDER/MODEL      e.g. deepseek/deepseek-v4-pro, claude, claude/opus, codex, system
      -C, --cd FOLDER                 the folder to work in
      -c, --continue                  go on with the folder's latest conversation
          --mode ask|edits|auto|plan  what may be done without asking (ask)
          --effort low|medium|high|max
      -q, --quiet                     only the answer, nothing of the tools
  loriner find WORDS …               search all conversations
  loriner agents …                   agents with a life of their own: see `loriner agents help`
  loriner groups …                   agents that work together: see `loriner groups help`
  loriner models [PROVIDER]          providers, or the models of one
  loriner key PROVIDER               save an API key (read from the terminal or a pipe)
  loriner login claude|codex|google  sign in in the browser
  loriner logout claude|codex|google
  loriner mail [add|remove ADDRESS]  Gmail for the agents: list, connect (reads an app password), disconnect
  loriner status                     accounts and keys
";

/// Some: it was something for the terminal, and this is how it ended.
pub fn run(args: &[String]) -> Option<i32> {
    let command = args.first()?.as_str();
    let rest = &args[1..];
    let work: std::pin::Pin<Box<dyn Future<Output = Result<(), String>>>> = match command {
        "run" => Box::pin(ask(rest.to_vec())),
        "find" if !rest.is_empty() => Box::pin(std::future::ready(find(&rest.join(" ")))),
        "models" => Box::pin(models(rest.first().cloned())),
        "key" => Box::pin(key(rest.first().cloned())),
        "login" => Box::pin(login(rest.first().cloned())),
        "logout" => Box::pin(async move { accounts::sign_out(account(args.get(1))?).await }),
        "mail" => Box::pin(post(rest.to_vec())),
        "status" => Box::pin(status()),
        "agents" => Box::pin(cli_agents::run(rest.to_vec())),
        "groups" => Box::pin(cli_groups::run(rest.to_vec())),
        "browser" if rest.len() == 1 => Box::pin(std::future::ready(loriner_core::browser::keeper::main(&rest[0]))),
        "agent-tools" => Box::pin(std::future::ready(cli_agents::tools(rest))),
        "help" | "-h" | "--help" => {
            print!("{}", if swedish() { HELP_SV } else { HELP_EN });
            return Some(0);
        }
        "-V" | "--version" => {
            println!("loriner {}", env!("CARGO_PKG_VERSION"));
            return Some(0);
        }
        _ => return None,
    };
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("a runtime");
    let done = rt.block_on(work);
    rt.shutdown_background();
    Some(match done {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("loriner: {e}");
            1
        }
    })
}

fn account(name: Option<&String>) -> Result<Account, String> {
    match name.map(String::as_str) {
        Some("claude") => Ok(Account::Claude),
        Some("codex" | "chatgpt" | "openai") => Ok(Account::Codex),
        Some("google" | "antigravity" | "agy") => Ok(Account::Google),
        _ => Err("claude, codex, google".into()),
    }
}

async fn status() -> Result<(), String> {
    for a in Account::ALL {
        let s = match accounts::status(a).await {
            Status::NotInstalled => tr("inte installerat", "not installed").into(),
            Status::SignedOut => tr("utloggad", "signed out").into(),
            Status::SignedIn(who) => format!("{} {who}", tr("inloggad", "signed in")),
            Status::Unknown(e) => e,
        };
        println!("{:<22} {s}", a.name());
    }
    if loriner_core::system::present() {
        println!("{:<22} {}", tr("Systemagenten", "The system agent"), loriner_core::system::agent().map_or_else(|e| e, |a| a.url));
    }
    let (config, keys) = (Config::load()?, Keys::load()?);
    for p in config.providers() {
        let from = match keys.source(&p) {
            KeyFrom::Saved => tr("sparad nyckel", "saved key"),
            KeyFrom::Environment => tr("nyckel från miljön", "key from the environment"),
            KeyFrom::Local | KeyFrom::Missing => continue,
        };
        println!("{:<22} {from}", p.name);
    }
    Ok(())
}

fn find(words: &str) -> Result<(), String> {
    let metas = session::list();
    let color = std::io::stdout().is_terminal();
    let mut out = std::io::stdout().lock();
    let hits = loriner_core::find::find(&metas, words);
    for h in &hits {
        let Some(m) = metas.iter().find(|m| m.id == h.id) else { continue };
        let (a, b) = h.at;
        let line = if color { format!("{}\x1b[1m{}\x1b[0m{}", &h.line[..a], &h.line[a..b], &h.line[b..]) } else { h.line.clone() };
        // Whoever reads this may have had enough.
        if writeln!(out, "{}  ({}, {})\n  {line}", m.title, m.cwd.display(), session::ago(m.updated)).is_err() {
            break;
        }
    }
    if hits.is_empty() { Err(tr("det har ingen sagt", "nobody has said that").into()) } else { Ok(()) }
}

async fn models(provider: Option<String>) -> Result<(), String> {
    let (config, keys) = (Config::load()?, Keys::load()?);
    let mut out = std::io::stdout().lock();
    let Some(id) = provider else {
        for id in [engine::CLAUDE, engine::CODEX, engine::GOOGLE] {
            let _ = writeln!(out, "{id:<14} {}", Account::from_engine(id).map_or(id, Account::name));
        }
        for p in config.providers() {
            let _ = writeln!(out, "{:<14} {}", p.id, p.name);
        }
        return Ok(());
    };
    let list = if engine::is_agent(&id) {
        choose::models_of_agent(&id).await?
    } else {
        let p = config.provider(&id).ok_or_else(|| choose::parse(&id, &config).unwrap_err())?;
        choose::models_of(&p, &config, keys.get(&p), false).await?
    };
    for m in list {
        let window = m.window.map_or(String::new(), |w| format!("{}k", w / 1000));
        let price = m.price.map_or(String::new(), |p| format!("${:.2} / ${:.2}", p.input, p.output));
        if writeln!(out, "{:<48} {window:>7}  {price}", format!("{id}/{}", m.id)).is_err() {
            break;
        }
    }
    Ok(())
}

async fn key(provider: Option<String>) -> Result<(), String> {
    let (config, mut keys) = (Config::load()?, Keys::load()?);
    let id = provider.ok_or(tr("vilken leverantör? se `loriner models`", "which provider? see `loriner models`"))?;
    let service = loriner_core::search::service(&id);
    let p = config.provider(&id).or(service.cloned()).ok_or_else(|| format!("{id}: {}", tr("okänd leverantör", "unknown provider")))?;
    if let Some(page) = &p.key_page {
        eprintln!("{} {page}", tr("Nyckeln skapas på", "Keys are made at"));
    }
    let text = typed_secret(&format!("{} {}", tr("API-nyckel för", "API key for"), p.name))?;
    if service.is_none()
        && let Err(e) = choose::models_of(&p, &config, Some(text.trim().into()), true).await
    {
        eprintln!("{}: {e}", tr("varning, nyckeln gick inte att prova", "warning, the key could not be tried"));
    }
    keys.set(&p.id, &text)
}

fn typed_secret(what: &str) -> Result<String, String> {
    let mut text = String::new();
    if std::io::stdin().is_terminal() {
        eprint!("{what}: ");
        let _hidden = Hidden::new();
        std::io::stdin().read_line(&mut text).map_err(|e| e.to_string())?;
        eprintln!();
    } else {
        std::io::stdin().read_to_string(&mut text).map_err(|e| e.to_string())?;
    }
    Ok(text)
}

/// The mailboxes for the agents.
async fn post(args: Vec<String>) -> Result<(), String> {
    let (mut config, mut keys) = (Config::load()?, Keys::load()?);
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => {
            let usable = mail::usable();
            for a in config.mail.keys() {
                let how = if usable.contains(a) { tr("ansluten", "connected") } else { tr("Himalaya eller applösenordet saknas", "Himalaya or the app password is missing") };
                println!("{a:<34} {how}");
            }
            Ok(())
        }
        ["add", a] => {
            let a = mail::address(a)?;
            if mail::program().is_none() {
                return Err(format!("{}\n\n  {}\n", tr("Himalaya är inte installerat. Så här görs det:", "Himalaya is not installed. This does it:"), mail::install_command()));
            }
            eprintln!("{} {}", tr("Applösenord skapas på", "App passwords are made at"), mail::PASSWORD_PAGE);
            let password = mail::password(&typed_secret(&format!("{} {a}", tr("Applösenord för", "App password for")))?);
            let m = config.mail.get(&a).cloned().unwrap_or_default();
            mail::check(&a, &m, &password).await?;
            keys.set(&mail::key_name(&a), &password)?;
            config.mail.insert(a, m);
            config.save()?;
            println!("{}", tr("Ansluten.", "Connected."));
            Ok(())
        }
        ["remove", a] => {
            let a = mail::address(a)?;
            config.mail.remove(&a).ok_or_else(|| format!("{a}: {}", tr("inte ansluten", "not connected")))?;
            config.save()?;
            mail::forget(&a);
            keys.remove(&mail::key_name(&a))
        }
        _ => Err("loriner mail [add|remove ADDRESS]".into()),
    }
}

/// What is typed is not shown.
struct Hidden(Option<libc::termios>);

impl Hidden {
    fn new() -> Self {
        // SAFETY: the structure is filled in by the first call before it is used.
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &mut t) != 0 {
                return Self(None);
            }
            let old = t;
            t.c_lflag &= !libc::ECHO;
            libc::tcsetattr(0, libc::TCSANOW, &t);
            Self(Some(old))
        }
    }
}

impl Drop for Hidden {
    fn drop(&mut self) {
        if let Some(t) = &self.0 {
            // SAFETY: the settings that were there before.
            unsafe { libc::tcsetattr(0, libc::TCSANOW, t) };
        }
    }
}

/// Lines from the terminal, read on a thread of their own.
fn typed() -> mpsc::UnboundedReceiver<String> {
    let (tx, rx) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for l in std::io::stdin().lines().map_while(Result::ok) {
            if tx.send(l).is_err() {
                break;
            }
        }
    });
    rx
}

async fn login(name: Option<String>) -> Result<(), String> {
    let a = account(name.as_ref())?;
    if accounts::find(a).is_none() {
        return Err(format!(
            "{} {}\n\n  {}\n",
            a.name(),
            tr("är inte installerat. Tillverkarens eget sätt:", "is not installed. The maker's own way:"),
            a.install_command()
        ));
    }
    let (tx, mut rx) = mpsc::unbounded_channel();
    let work = accounts::sign_in(a, tx, typed());
    tokio::pin!(work);
    loop {
        tokio::select! {
            r = &mut work => {
                r?;
                println!("{}", tr("Inloggad.", "Signed in."));
                return Ok(());
            }
            Some(s) = rx.recv() => match s {
                Step::Said(t) => println!("{t}"),
                Step::Page(p) => println!("{p}"),
                Step::Code => println!("{}", tr("Klistra in koden från sidan om den visar en:", "Paste the code from the page if it shows one:")),
            },
        }
    }
}

async fn ask(args: Vec<String>) -> Result<(), String> {
    let config = Config::load()?;
    let keys = Keys::load()?;
    let (mut choice, mut mode, mut quiet) = (None, Mode::Ask, false);
    let mut cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let (mut effort, mut on) = (None, false);
    let mut words: Vec<String> = Vec::new();
    let mut args = args.into_iter();
    while let Some(a) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{a}: {}", tr("ett värde saknas", "a value is missing")));
        match a.as_str() {
            "-m" | "--model" => choice = Some(choose::parse(&value()?, &config)?),
            "-C" | "--cd" => cwd = loriner_core::paths::expand(&value()?),
            "--mode" => mode = Mode::from_id(&value()?).ok_or("--mode ask|edits|auto|plan")?,
            "--effort" => {
                let v = value()?;
                effort = Some(loriner_core::wire::Effort::ALL.into_iter().find(|e| e.word() == Some(&v)).ok_or("--effort low|medium|high|max")?);
            }
            "-q" | "--quiet" => quiet = true,
            "-c" | "--continue" => on = true,
            "--" => words.extend(args.by_ref()),
            o if o.starts_with('-') && o.len() > 1 => return Err(format!("{o}: {}", tr("okänt val", "unknown option"))),
            _ => words.push(a),
        }
    }
    let piped = !std::io::stdin().is_terminal();
    let mut text = words.join(" ");
    if piped && (text.is_empty() || text == "-") {
        text.clear();
        std::io::stdin().read_to_string(&mut text).map_err(|e| e.to_string())?;
    }
    if text.trim().is_empty() {
        return Err(tr("ingen fråga", "no question").into());
    }
    let cwd: PathBuf = cwd.canonicalize().map_err(|e| format!("{}: {e}", cwd.display()))?;
    let text = loriner_core::kit::whole(&cwd, &text).unwrap_or(text);
    let old = if on {
        let latest = session::list().into_iter().find(|m| m.cwd == cwd && m.agent.is_none());
        let latest = latest.ok_or(tr("det finns inget samtal i den här mappen", "there is no conversation in this folder"))?;
        Some(Session::load(&latest.id)?)
    } else {
        None
    };
    let mut choice: Choice = match (choice, &old) {
        (Some(c), _) => c,
        (None, Some(s)) => s.meta.choice.clone(),
        (None, None) => choose::first(&config, &keys)
            .await
            .ok_or(tr("ingen modell: logga in med `loriner login` eller lägg till en nyckel med `loriner key`", "no model: sign in with `loriner login` or add a key with `loriner key`"))?,
    };
    if let Some(e) = effort {
        choice.effort = e;
    }
    // The size of the model's memory and its price are in the list.
    if let Some(p) = config.provider(&choice.engine) {
        if !choice.model.is_empty() {
            choose::know(&p, &config, keys.get(&p)).await;
        } else if let Ok(list) = choose::models_of(&p, &config, keys.get(&p), false).await
            && let Some(m) = choose::good(&list)
        {
            choice.model.clone_from(&m.id);
        }
    }
    let source = choose::source(&choice, &config, &keys)?;
    let mut session = match old {
        Some(mut s) => {
            (s.meta.choice, s.meta.mode) = (choice.clone(), mode);
            s
        }
        None => Session::new(cwd, choice.clone(), mode),
    };
    let prompt = session.ask(text, Vec::new(), source, &config)?;
    let (handle, mut events) = engine::spawn(choice.line());
    handle.send(Command::Prompt(Box::new(prompt)));
    // Without someone at the keyboard, every question is answered with no.
    let mut lines = (!piped).then(typed);
    let color = std::io::stderr().is_terminal();
    let dim = |t: &str| if color { format!("\x1b[2m{t}\x1b[0m") } else { t.to_string() };
    let mut fresh = true;
    while let Some(e) = events.recv().await {
        if let Err(e) = session.apply(&e) {
            eprintln!("loriner: {e}");
        }
        match e {
            Event::Text(t) => {
                print!("{t}");
                let _ = std::io::stdout().flush();
                fresh = t.ends_with('\n') || (t.is_empty() && fresh);
            }
            Event::ToolStart(t) if !quiet => {
                if !fresh {
                    println!();
                    fresh = true;
                }
                eprintln!("{}", dim(&format!("▸ {} {}", t.name, t.title)));
            }
            Event::ToolEnd { ok: false, output, .. } if !quiet => {
                eprintln!("{}", dim(&format!("  {}: {}", tr("misslyckades", "failed"), output.lines().last().unwrap_or_default())));
            }
            Event::Plan(steps) if !quiet => {
                for s in steps {
                    let mark = match s.status {
                        StepStatus::Todo => "○",
                        StepStatus::Doing => "◐",
                        StepStatus::Done => "●",
                    };
                    eprintln!("{}", dim(&format!("  {mark} {}", s.text)));
                }
            }
            Event::Notice(n) => eprintln!("{}", dim(&n)),
            Event::Ask(a) => {
                eprintln!("\n{} {}\n{}", tr("Får jag?", "May I?"), a.tool.name, a.detail);
                if let Some(d) = &a.diff {
                    eprintln!("{d}");
                }
                let choice = match &mut lines {
                    Some(l) => {
                        let always = a.always.as_ref().map(|w| format!(" / a = {} ({w})", tr("alltid", "always"))).unwrap_or_default();
                        eprint!("{}{always}: ", tr("j = ja / n = nej", "y = yes / n = no"));
                        match l.recv().await.as_deref().map(str::trim) {
                            Some("j" | "ja" | "y" | "yes") => event::Choice::Once,
                            Some("a") if a.always.is_some() => event::Choice::Always,
                            _ => event::Choice::Deny,
                        }
                    }
                    None => {
                        eprintln!("{}", tr("nej: ingen att fråga (se --mode)", "no: nobody to ask (see --mode)"));
                        event::Choice::Deny
                    }
                };
                handle.send(Command::Answer { id: a.id, choice });
            }
            Event::Done | Event::Stopped => {
                if !fresh {
                    println!();
                }
                return Ok(());
            }
            Event::Failed(e) => {
                if !fresh {
                    println!();
                }
                return Err(e);
            }
            _ => {}
        }
    }
    Err(tr("agenten försvann", "the agent went away").into())
}
