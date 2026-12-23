//! Groups from the terminal: `loriner groups …`.

use std::io::{BufRead, IsTerminal};

use loriner_core::{
    bots::{
        Home,
        groups::{Board, Change, Status, Who},
        ideas, linear, work,
    },
    choose,
    config::Config,
    paths,
    session::ago,
    words::{swedish, tr},
};

const HELP_SV: &str = "\
loriner groups – agenter som arbetar tillsammans

  loriner groups                         vilka som finns och hur det går
  loriner groups new MALL [NAMN]         skapa en: build, study eller bare
      -m, --model LEVERANTÖR/MODELL        för alla i den
      -C, --cd MAPP                        deras gemensamma mapp
  loriner groups show GRUPP|KEY-3        tavlan, eller ett ärende med sin tråd
  loriner groups add GRUPP \"rubrik\"      ett nytt ärende
      -t, --text \"…\"                       vad som ska göras
      -a, --agent NAMN                     annars den som leder
      -p, --part-of KEY-3                  en del av ett annat
      --after KEY-2                        först när det är klart
  loriner groups say GRUPP|KEY-3 \"text\"  skriv i chatten eller i ett ärende; @namn väcker
  loriner groups move KEY-3 LÄGE         backlog, todo, doing, waiting, review, done, canceled
  loriner groups give KEY-3 NAMN|nobody
  loriner groups join|leave|lead GRUPP NAMN
  loriner groups pause|resume|go-on GRUPP
  loriner groups delete GRUPP
  loriner groups linear NAMN             ge agenten ett eget namn i Linear
  loriner groups linear NAMN off
";

const HELP_EN: &str = "\
loriner groups – agents that work together

  loriner groups                         those there are, and how they are doing
  loriner groups new TEMPLATE [NAME]     make one: build, study or bare
      -m, --model PROVIDER/MODEL           for everybody in it
      -C, --cd FOLDER                      the folder they share
  loriner groups show GROUP|KEY-3        the board, or an issue with its thread
  loriner groups add GROUP \"title\"       a new issue
      -t, --text \"…\"                       what is to be done
      -a, --agent NAME                     otherwise the one who leads
      -p, --part-of KEY-3                  a part of another
      --after KEY-2                        only when that is done
  loriner groups say GROUP|KEY-3 \"text\"  write in the chat or on an issue; @name wakes
  loriner groups move KEY-3 STATUS       backlog, todo, doing, waiting, review, done, canceled
  loriner groups give KEY-3 NAME|nobody
  loriner groups join|leave|lead GROUP NAME
  loriner groups pause|resume|go-on GROUP
  loriner groups delete GROUP
  loriner groups linear NAME             give the agent a name of its own in Linear
  loriner groups linear NAME off
";

pub async fn run(args: Vec<String>) -> Result<(), String> {
    let home = Home::default();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let user = Who::User;
    let of = |on: &str| home.find_issue(on).or_else(|_| home.find_board(on).map(|b| (b, 0)));
    let change = |on: &str, c: Change| home.find_issue(on).and_then(|(b, n)| home.change_issue(&b.group.id, n, &user, c));
    match args[..] {
        [] | ["list"] => list(&home),
        ["help" | "-h" | "--help"] => {
            print!("{}", if swedish() { HELP_SV } else { HELP_EN });
            Ok(())
        }
        ["new", template, ref rest @ ..] => new(&home, template, rest),
        ["show", on] => {
            let (b, n) = of(on)?;
            print!("{}", if n == 0 && !on.contains('-') { board(&b) } else { b.whole(n)? });
            println!();
            Ok(())
        }
        ["add", group, title, ref rest @ ..] => {
            let b = home.find_board(group)?;
            let mut c = Change { title: Some(title.into()), ..Change::default() };
            let number = |on: &str| home.find_issue(on).map(|(_, n)| n);
            for o in rest.chunks(2) {
                match o {
                    ["-t" | "--text", v] => c.text = Some((*v).into()),
                    ["-a" | "--agent", v] => c.agent = Some(Some(home.find(v)?.id)),
                    ["-p" | "--part-of", v] => c.parent = Some(Some(number(v)?)),
                    ["--after", v] => c.after.get_or_insert_default().push(number(v)?),
                    o => return Err(format!("{}: {}", o.join(" "), tr("okänt val", "unknown option"))),
                }
            }
            let n = home.add_issue(&b.group.id, &user, c)?;
            println!("{}", b.name_of(n));
            hint(&home);
            Ok(())
        }
        ["say", on, ref text @ ..] if !text.is_empty() => {
            let (b, n) = of(on)?;
            home.say(&b.group.id, n, &user, &text.join(" "))?;
            hint(&home);
            Ok(())
        }
        ["move", on, status] => change(on, Change { status: Some(status.parse::<Status>()?), ..Change::default() }),
        ["give", on, "nobody"] => change(on, Change { agent: Some(None), ..Change::default() }),
        ["give", on, name] => change(on, Change { agent: Some(Some(home.find(name)?.id)), ..Change::default() }),
        [word @ ("join" | "leave" | "lead"), group, name] => {
            let bot = home.find(name)?.id;
            home.with_board(&home.find_board(group)?.group.id, |b| {
                let g = &mut b.group;
                if word == "leave" {
                    g.members.retain(|m| *m != bot);
                } else if !g.members.contains(&bot) {
                    g.members.push(bot.clone());
                }
                if word == "lead" {
                    g.lead = Some(bot);
                }
                let lead = g.lead.take().filter(|l| g.members.contains(l));
                g.lead = lead.or_else(|| g.members.first().cloned());
                Ok(())
            })
        }
        [word @ ("pause" | "resume"), group] => home.with_board(&home.find_board(group)?.group.id, |b| {
            b.group.paused = word == "pause";
            Ok(())
        }),
        ["go-on", group] => home.go_on(&home.find_board(group)?.group.id),
        ["delete", group] => home.delete_group(&home.find_board(group)?.group.id),
        ["linear", name, "off"] => linear::disconnect(&home, &home.find(name)?.id),
        ["linear", name] => connect(&home, &home.find(name)?.id).await,
        _ => Err(tr("se `loriner groups help`", "see `loriner groups help`").into()),
    }
}

fn hint(home: &Home) {
    if !work::is_going(home) {
        eprintln!("{}", tr("De tar det när appen öppnas eller bakgrundstjänsten går.", "They take it when the app is opened or the background service runs."));
    }
}

fn list(home: &Home) -> Result<(), String> {
    let all = home.boards();
    if all.is_empty() {
        println!("{}", tr("Inga än. Skapa en: loriner groups new build -C MAPP", "None yet. Make one: loriner groups new build -C FOLDER"));
    }
    for b in all {
        let b = match b {
            Ok(b) => b,
            Err(e) => {
                eprintln!("loriner: {e}");
                continue;
            }
        };
        let mut what = Vec::new();
        if b.group.paused {
            what.push(tr("pausad", "paused").to_string());
        } else if b.rests() {
            what.push(tr("vilar: `go-on` väcker den", "rests: `go-on` wakes it").to_string());
        }
        for s in Status::ALL {
            let n = b.issues.iter().filter(|i| i.status == s).count();
            if n > 0 {
                what.push(format!("{n} {}", s.name().to_lowercase()));
            }
        }
        println!("{:<8} {:<20} {}", b.group.key, b.group.name, what.join(", "));
    }
    Ok(())
}

fn board(b: &Board) -> String {
    let mut out = format!("{} ({}): {}\n", b.group.name, b.group.key, b.group.members.join(", "));
    for s in Status::ALL {
        let mut some = b.issues.iter().filter(|i| i.status == s).peekable();
        if some.peek().is_some() {
            out += &format!("\n{}\n", s.name());
        }
        for i in some {
            let who = i.agent.as_deref().unwrap_or("–");
            let at = if i.working.is_empty() { ago(i.updated) } else { tr("arbetar", "working").into() };
            out += &format!("  {:<9} {:<14} {:>8}  {}\n", b.name_of(i.number), who, at, i.title);
        }
    }
    out
}

fn new(home: &Home, template: &str, args: &[&str]) -> Result<(), String> {
    let (mut choice, mut folder, mut name) = (None, None, None);
    let mut args = args.iter();
    while let Some(a) = args.next() {
        let mut value = || args.next().copied().ok_or_else(|| format!("{a}: {}", tr("ett värde saknas", "a value is missing")));
        match *a {
            "-m" | "--model" => choice = Some(choose::parse(value()?, &Config::load()?)?),
            "-C" | "--cd" => {
                let f = paths::expand(value()?);
                folder = Some(f.canonicalize().map_err(|e| format!("{}: {e}", f.display()))?);
            }
            o if o.starts_with('-') => return Err(format!("{o}: {}", tr("okänt val", "unknown option"))),
            n => name = Some(n.to_string()),
        }
    }
    let g = ideas::found(home, template, |g, bots| {
        g.folder = folder;
        if let Some(n) = name {
            g.name = n;
        }
        for b in bots {
            b.choice.clone_from(&choice);
        }
    })?;
    println!("{}  {}: {}", g.key, g.name, g.members.join(", "));
    Ok(())
}

/// The two keys are asked for, so that they do not end up in the history.
async fn connect(home: &Home, bot: &str) -> Result<(), String> {
    if std::io::stdin().is_terminal() {
        eprintln!(
            "{}\n  {}\n",
            tr("Skapa en app med agentens namn här, och slå på \"Client credentials\":", "Make an app with the agent's name here, and turn on \"Client credentials\":"),
            linear::NEW_APP
        );
    }
    let mut lines = std::io::stdin().lock().lines();
    let mut ask = |what: &str| {
        eprint!("{what}: ");
        lines.next().and_then(Result::ok).map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).ok_or(format!("{what}: {}", tr("saknas", "missing")))
    };
    let (id, secret) = (ask("Client ID")?, ask("Client secret")?);
    let s = linear::connect(home, bot, &id, &secret).await?;
    println!("{} @{} ({})", tr("Ansluten till Linear som", "Connected to Linear as"), s.name, s.workspace);
    Ok(())
}
