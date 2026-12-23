//! Standing agents from the terminal: `loriner agents …`.

use std::{io::IsTerminal, time::Duration};

use loriner_core::{
    bots::{Bot, Home, Waiting, ideas, seconds, serve, work},
    choose,
    config::Config,
    event::Choice,
    paths,
    session::{self, How, Session, ago},
    transcript::Entry,
    words::{swedish, tr},
};
use tokio::time::sleep;

use crate::{background, notify};

const HELP_SV: &str = "\
loriner agents – självständiga agenter

  loriner agents                         vilka som finns och vad de gör härnäst
  loriner agents new MALL [NAMN]         skapa en: brief, keeper, project, research eller empty
      -m, --model LEVERANTÖR/MODELL        annars den som är vald i appen
      -C, --cd MAPP                        annars en egen mapp
  loriner agents run NAMN [\"uppgift\"]    låt den arbeta nu, och vänta på svaret
  loriner agents tell NAMN \"uppgift\"     lägg en uppgift i dess inkorg
  loriner agents log NAMN                vad den har gjort
  loriner agents allow|deny NAMN         svara på det den frågar om
  loriner agents pause|resume|stop NAMN  (pause och resume utan namn gäller alla)
  loriner agents background on|off       arbeta även när fönstret är stängt
  loriner agents serve                   håll dem igång härifrån
";

const HELP_EN: &str = "\
loriner agents – agents with a life of their own

  loriner agents                         those there are, and what they do next
  loriner agents new TEMPLATE [NAME]     make one: brief, keeper, project, research or empty
      -m, --model PROVIDER/MODEL           otherwise the one chosen in the app
      -C, --cd FOLDER                      otherwise a folder of its own
  loriner agents run NAME [\"task\"]       have it work now, and wait for the answer
  loriner agents tell NAME \"task\"        put a task in its inbox
  loriner agents log NAME                what it has done
  loriner agents allow|deny NAME         answer what it asks about
  loriner agents pause|resume|stop NAME  (pause and resume without a name are for all)
  loriner agents background on|off       work also when the window is closed
  loriner agents serve                   keep them going from here
";

pub async fn run(args: Vec<String>) -> Result<(), String> {
    let home = Home::default();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        [] | ["list"] => list(&home),
        ["help" | "-h" | "--help"] => {
            print!("{}", if swedish() { HELP_SV } else { HELP_EN });
            Ok(())
        }
        ["new", template, ref rest @ ..] => new(&home, template, rest),
        ["run", name, ref task @ ..] => now(&home, &home.find(name)?, &task.join(" ")).await,
        ["tell", name, ref task @ ..] if !task.is_empty() => {
            let task = task.join(" ");
            home.tell(&home.find(name)?.id, &short(&task), &task)?;
            if !work::is_going(&home) {
                eprintln!("{}", tr("Den får det när appen öppnas eller bakgrundstjänsten går.", "It gets it when the app is opened or the background service runs."));
            }
            Ok(())
        }
        ["log", name] => log(&home, &home.find(name)?),
        [word @ ("allow" | "deny"), name] => {
            let bot = home.find(name)?;
            let ask = home.asks(&bot.id).into_iter().next().ok_or(tr("den frågar inte om något", "it does not ask for anything"))?;
            println!("{}", ask.detail);
            home.answer(&bot.id, &ask.id, if word == "allow" { Choice::Once } else { Choice::Deny })
        }
        [word @ ("pause" | "resume")] => home.pause_all(word == "pause"),
        [word @ ("pause" | "resume"), name] => {
            let bot = home.find(name)?;
            home.save(&Bot { paused: word == "pause", ..bot })
        }
        ["stop", name] => home.stop(&home.find(name)?.id),
        ["background", word @ ("on" | "off")] => background::set(word == "on"),
        ["serve"] => {
            // The folder may not be there before the first agent is.
            std::fs::create_dir_all(&home.root).map_err(|e| format!("{}: {e}", home.root.display()))?;
            let tell = notify::start(home.clone(), open);
            work::keep_going(home, tell).await;
            Ok(())
        }
        _ => Err(tr("se `loriner agents help`", "see `loriner agents help`").into()),
    }
}

/// The tools of an agent, for a program that speaks MCP.
pub fn tools(args: &[String]) -> Result<(), String> {
    match args {
        [id, hops] => serve::run(id, hops, None),
        [id, hops, on] => serve::run(id, hops, Some(on)),
        _ => Err("agent-tools ID HOPS [ISSUE]".into()),
    }
}

/// A window with the conversation, from the service.
fn open(session: String) {
    let Ok(program) = std::env::current_exe() else { return };
    let mut c = if std::env::var_os("INVOCATION_ID").is_some() {
        // Of its own, or the window would close when the service does.
        let mut c = std::process::Command::new("systemd-run");
        c.args(["--user", "--collect", "--quiet"]).arg(program);
        c
    } else {
        std::process::Command::new(program)
    };
    if let Ok(mut child) = c.args(["--open", &session]).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

fn short(task: &str) -> String {
    let line = task.lines().next().unwrap_or_default();
    line.chars().take(60).collect()
}

fn list(home: &Home) -> Result<(), String> {
    let all = home.list();
    if all.is_empty() {
        println!("{}", tr("Inga än. Skapa en: loriner agents new brief", "None yet. Make one: loriner agents new brief"));
        return Ok(());
    }
    for b in all {
        let bot = match b {
            Ok(b) => b,
            Err(e) => {
                eprintln!("loriner: {e}");
                continue;
            }
        };
        let asks = home.asks(&bot.id).len();
        let what = if bot.paused || home.all_paused() {
            tr("pausad", "paused").to_string()
        } else if asks > 0 {
            format!("{} ({asks})", tr("väntar på ditt svar", "waits for your answer"))
        } else {
            home.next_words(&bot).unwrap_or_default()
        };
        println!("{:<22} {what}", bot.id);
    }
    if !work::is_going(home) {
        eprintln!(
            "\n{}",
            tr(
                "Ingen håller dem igång just nu: öppna appen eller kör `loriner agents background on`.",
                "Nobody keeps them going right now: open the app, or run `loriner agents background on`.",
            )
        );
    }
    Ok(())
}

fn new(home: &Home, template: &str, args: &[&str]) -> Result<(), String> {
    let mut bot = ideas::of(template).ok_or_else(|| ideas::NAMES.join(", "))?;
    let mut args = args.iter();
    while let Some(a) = args.next() {
        let mut value = || args.next().copied().ok_or_else(|| format!("{a}: {}", tr("ett värde saknas", "a value is missing")));
        match *a {
            "-m" | "--model" => bot.choice = Some(choose::parse(value()?, &Config::load()?)?),
            "-C" | "--cd" => {
                let f = paths::expand(value()?);
                bot.folder = Some(f.canonicalize().map_err(|e| format!("{}: {e}", f.display()))?);
            }
            o if o.starts_with('-') => return Err(format!("{o}: {}", tr("okänt val", "unknown option"))),
            name => bot.name = name.into(),
        }
    }
    let bot = home.create(bot)?;
    println!("{}  {}", bot.id, paths::short(&home.folder(&bot.id).join("agent.toml")));
    Ok(())
}

fn log(home: &Home, bot: &Bot) -> Result<(), String> {
    for m in session::list().into_iter().filter(|m| m.agent.as_ref() == Some(&bot.id)).take(20) {
        let Some(r) = m.run else { continue };
        let mark = match r.how {
            How::Working => "…",
            How::Done => "●",
            How::Quiet => "○",
            How::Failed => "✗",
        };
        println!("{mark} {:>7}  {}  {}", ago(m.updated), m.title, r.gist.lines().next().unwrap_or_default());
    }
    let s = home.state(&bot.id);
    println!("\n{}: {} {}, {} {}, ${:.3}", tr("I dag", "Today"), s.runs, tr("gånger", "times"), s.tokens, tr("token", "tokens"), s.dollars);
    Ok(())
}

/// One task from beginning to end, with its questions in the terminal.
async fn now(home: &Home, bot: &Bot, task: &str) -> Result<(), String> {
    let (title, text) = match bot.routines.first() {
        _ if !task.is_empty() => (short(task), task.to_string()),
        Some(r) => (r.name.clone(), r.prompt.clone()),
        None => return Err(tr("vad ska den göra?", "what is it to do?").into()),
    };
    let begun = seconds();
    let known: Vec<String> = session::list().into_iter().map(|m| m.id).collect();
    let helped = if work::is_going(home) {
        home.tell(&bot.id, &title, &text)?;
        None
    } else {
        Some(tokio::spawn(work::now(home.clone(), std::sync::Arc::new(|_| {}), bot.clone(), title, text)))
    };
    let mut asked: Vec<String> = Vec::new();
    loop {
        sleep(Duration::from_millis(200)).await;
        for ask in home.asks(&bot.id) {
            if !asked.contains(&ask.id) {
                asked.push(ask.id.clone());
                let (home, id) = (home.clone(), bot.id.clone());
                tokio::task::spawn_blocking(move || question(&home, &id, &ask));
            }
        }
        let mine = |m: &session::Meta| m.agent.as_ref() == Some(&bot.id) && m.run.is_some() && !known.contains(&m.id) && m.created >= begun;
        let Some(m) = session::list().into_iter().filter(mine).min_by_key(|m| m.id.clone()) else {
            if helped.as_ref().is_some_and(|h| h.is_finished()) {
                return Err(tr("den började aldrig", "it never began").into());
            }
            continue;
        };
        let r = m.run.expect("only those that have one");
        match r.how {
            How::Working => {}
            How::Failed => return Err(r.gist),
            How::Quiet => {
                eprintln!("{}", tr("Inget att berätta.", "Nothing to tell."));
                return Ok(());
            }
            How::Done => {
                let s = Session::load(&m.id)?;
                let last = s.transcript.entries.iter().rev().find_map(|e| if let Entry::Text(t) = e { Some(t) } else { None });
                println!("{}", last.map_or("", |t| t.trim()));
                return Ok(());
            }
        }
    }
}

fn question(home: &Home, id: &str, ask: &Waiting) {
    eprintln!("\n{} {}\n{}", tr("Får jag?", "May I?"), ask.tool.name, ask.detail);
    if !std::io::stdin().is_terminal() {
        eprintln!("{}", tr("nej: ingen att fråga", "no: nobody to ask"));
        let _ = home.answer(id, &ask.id, Choice::Deny);
        return;
    }
    let always = ask.always.as_ref().map(|r| format!(" / a = {} ({})", tr("alltid", "always"), r.words())).unwrap_or_default();
    eprint!("{}{always}: ", tr("j = ja / n = nej", "y = yes / n = no"));
    let mut said = String::new();
    let _ = std::io::stdin().read_line(&mut said);
    let choice = match said.trim() {
        "j" | "ja" | "y" | "yes" => Choice::Once,
        "a" if ask.always.is_some() => Choice::Always,
        _ => Choice::Deny,
    };
    let _ = home.answer(id, &ask.id, choice);
}
