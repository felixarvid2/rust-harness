//! Agents to begin with. What they are told is the user's to change, so it is
//! written in the user's language.

use super::{Bot, Limits, Routine};
use crate::{
    permission::{Mode, Rule},
    words::tr,
};

pub const NAMES: [&str; 5] = ["brief", "keeper", "project", "research", "empty"];

fn routine(name: &str, when: &str, prompt: &str) -> Routine {
    Routine { name: name.into(), when: when.parse().expect("a time"), prompt: prompt.into(), on: true }
}

fn runs(all: &[&str]) -> Vec<Rule> {
    all.iter().map(|c| Rule::Command((*c).into())).collect()
}

pub fn of(id: &str) -> Option<Bot> {
    Some(match id {
        "brief" => Bot {
            name: tr("Morgonläsaren", "Morning Reader").into(),
            about: tr("Läser nyheterna och berättar det viktiga varje morgon", "Reads the news and tells you what matters every morning").into(),
            instructions: tr(
                "Jag är intresserad av: Linux, öppen källkod och AI.\n\nLäs förstasidorna och de artiklar som verkar viktiga, t.ex. på lwn.net, \
                phoronix.com och news.ycombinator.com. Skriv högst sju punkter, var och en med vad som hänt, varför det spelar roll och en länk. \
                Kom ihåg vad du redan har berättat och ta inte upp det igen om inget nytt har hänt.",
                "I am interested in: Linux, open source and AI.\n\nRead the front pages and the articles that seem important, for example at lwn.net, \
                phoronix.com and news.ycombinator.com. Write at most seven points, each with what happened, why it matters and a link. \
                Remember what you have already told me, and do not bring it up again unless something new has happened.",
            )
            .into(),
            allow: vec![Rule::Web],
            routines: vec![routine(
                tr("Morgonens nyheter", "The morning's news"),
                "daily 07:00",
                tr("Skriv morgonens sammanfattning.", "Write this morning's summary."),
            )],
            ..Bot::default()
        },
        "keeper" => Bot {
            name: tr("Datorvakten", "System Keeper").into(),
            about: tr("Håller ett öga på datorn och säger till när något är fel", "Keeps an eye on the computer and tells you when something is wrong").into(),
            instructions: tr(
                "Se efter om datorn mår bra: tjänster som inte går, nya fel i loggen, diskar som snart är fulla, ont om minne.\n\n\
                Ändra ingenting själv. Är något fel: säg vad, hur allvarligt det är och vilket kommando som rättar det. \
                Kom ihåg fel som jag har sagt är ofarliga, och säg bara till om det som är nytt.",
                "See whether the computer is well: services that have failed, new errors in the log, disks that are nearly full, little memory left.\n\n\
                Change nothing yourself. If something is wrong, say what, how serious it is and which command puts it right. \
                Remember the errors that I have said are harmless, and only tell me about what is new.",
            )
            .into(),
            mode: Mode::Ask,
            allow: runs(&["systemctl --failed", "systemctl status", "systemctl --user --failed", "journalctl -p", "journalctl -b -p", "df -h", "free -h", "uptime"]),
            routines: vec![routine(
                tr("Titta till datorn", "Look at the computer"),
                "every 6h",
                tr("Se efter hur datorn mår.", "See how the computer is doing."),
            )],
            ..Bot::default()
        },
        "project" => Bot {
            name: tr("Projektvakten", "Project Keeper").into(),
            about: tr("Bygger och testar ett projekt och letar efter det som gått sönder", "Builds and tests a project and looks for what has broken").into(),
            instructions: tr(
                "Mappen är ett projekt som jag arbetar med. Se vad som har ändrats sedan förra gången (git log), bygg det och kör testerna.\n\n\
                Har något gått sönder: hitta vilken ändring som gjorde det och föreslå en rättning som en diff. Ändra inget själv, gör inga commits och pusha inte. \
                Spara som en färdighet hur projektet byggs och testas.",
                "The folder is a project that I work on. See what has changed since the last time (git log), build it and run the tests.\n\n\
                If something has broken, find the change that did it and suggest a fix as a diff. Change nothing yourself, make no commits and do not push. \
                Save how the project is built and tested as a skill.",
            )
            .into(),
            mode: Mode::Ask,
            allow: runs(&["git log", "git status", "git show", "git diff"]),
            routines: vec![routine(
                tr("Bygg och testa", "Build and test"),
                "mon-fri 08:00",
                tr("Se vad som är nytt, bygg och testa.", "See what is new, build and test."),
            )],
            ..Bot::default()
        },
        "research" => Bot {
            name: tr("Utforskaren", "Researcher").into(),
            about: tr("Arbetar själv vidare med en fråga, lite i taget", "Works on a question by itself, a little at a time").into(),
            instructions: tr(
                "Frågan: (skriv här vad du vill veta)\n\nArbeta med den lite i taget. Håll en fil, anteckningar.md, i din mapp med vad du har funnit, \
                med länk till varje källa, vad du inte vet än och vad du ska göra härnäst. Säg till när du har funnit något som ändrar svaret, \
                och när du tycker att frågan är besvarad.",
                "The question: (write what you want to know here)\n\nWork on it a little at a time. Keep a file, notes.md, in your folder with what you have found, \
                with a link to each source, what you do not know yet and what to do next. Tell me when you have found something that changes the answer, \
                and when you think the question is answered.",
            )
            .into(),
            allow: vec![Rule::Web],
            pulse: Some("every 4h".parse().expect("a time")),
            limits: Limits { runs_a_day: 6, ..Limits::default() },
            ..Bot::default()
        },
        "empty" => Bot { name: tr("Min agent", "My agent").into(), ..Bot::default() },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_of_them_can_be_made() {
        for n in NAMES {
            let b = of(n).unwrap();
            assert!(!b.name.is_empty());
            let text = toml::to_string_pretty(&b).unwrap();
            assert_eq!(toml::from_str::<Bot>(&text).unwrap(), b);
            assert!(b.mode != Mode::Auto);
        }
        assert!(of("x").is_none());
    }
}
