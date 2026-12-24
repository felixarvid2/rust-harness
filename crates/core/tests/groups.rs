//! A group at work, with a pretend model: an issue that is split into parts,
//! a word from the user, and many at the same time.

mod common;

use std::sync::{Arc, Mutex};

use common::until;
use loriner_core::{
    bots::{
        Bot, Home,
        groups::{Board, Change, Group, Status, Who},
        work::{self, Note, Said},
    },
    session::{self, Session},
    transcript::Entry,
};

#[test]
fn together() {
    let here = common::start();
    tokio::runtime::Runtime::new().unwrap().block_on(work_of(&here.log));
}

async fn work_of(log: &std::path::Path) {
    let home = Home::default();
    let notes: Arc<Mutex<Vec<Note>>> = Arc::default();
    let heard = notes.clone();
    let members = ["lea", "ada", "bo", "cy", "di", "eli"];
    for name in members {
        home.create(Bot { name: name.into(), ..Bot::default() }).unwrap();
    }
    let g = Group { name: "Laget".into(), about: "Vi bygger en båt".into(), members: members.map(String::from).to_vec(), lead: Some("lea".into()), ..Group::default() };
    let g = home.create_group(g).unwrap().id;
    tokio::spawn(work::keep_going(home.clone(), Arc::new(move |n| heard.lock().unwrap().push(n))));
    let board = || home.board(&g).unwrap();
    let status = |b: &Board, n: u32| b.issue(n).map(|i| i.status);
    let new = |title: &str, text: &str, agent: Option<&str>| {
        let agent = agent.map(|a| Some(a.to_string()));
        home.add_issue(&g, &Who::User, Change { title: Some(title.into()), text: Some(text.into()), agent, ..Change::default() }).unwrap()
    };

    // The one who leads gives a part away, is woken when it is done, and only
    // then is the whole ready for the user.
    new("Båten", "call: issue {\"title\": \"Skrovet\", \"text\": \"run: echo skrov > skrov.txt\", \"agent\": \"ada\"}", None);
    home.save(&Bot { allow: vec![loriner_core::permission::Rule::Command("echo".into())], ..home.load("ada").unwrap() }).unwrap();
    let ask = until("a question or the end", || {
        let b = board();
        if status(&b, 1) == Some(Status::Review) { Some(None) } else { home.asks("ada").pop().map(Some) }
    })
    .await;
    if let Some(a) = ask {
        home.answer("ada", &a.id, loriner_core::event::Choice::Once).unwrap();
    }
    until("the whole", || (status(&board(), 1) == Some(Status::Review)).then_some(())).await;
    let b = board();
    let part = b.issue(2).unwrap();
    assert_eq!((part.status, part.parent, part.by.clone(), part.agent.as_deref()), (Status::Done, Some(1), Who::Agent("lea".into()), Some("ada")));
    assert_eq!(part.comments[0].text, "Klart: verktyget har körts.");
    assert_eq!(std::fs::read_to_string(home.groups().join("laget/files/skrov.txt")).unwrap(), "skrov\n");
    // Twice at the whole, in one conversation, and once at the part.
    let runs: Vec<_> = session::list().into_iter().filter(|m| m.on.is_some()).collect();
    let asked = |on: &str| {
        let m = runs.iter().find(|m| m.on.as_deref() == Some(on)).unwrap();
        let s = Session::load(&m.id).unwrap();
        s.transcript.entries.iter().filter(|e| matches!(e, Entry::User { .. })).count()
    };
    assert_eq!((runs.len(), asked("LAGE-1"), asked("LAGE-2")), (2, 2, 1));
    // One word to the user, about the whole.
    // It comes just after the board is changed. A question is a note too.
    let said = || notes.lock().unwrap().iter().filter(|n| matches!(n.what, Said::Done(_) | Said::Failed(_))).map(|n| n.on.clone()).collect::<Vec<_>>();
    until("a note", || (!said().is_empty()).then_some(())).await;
    assert_eq!(said(), [Some("LAGE-1".to_string())]);
    assert_eq!(home.state("lea").runs, 2);
    let sent = std::fs::read_to_string(log).unwrap();
    for t in ["Vi bygger en båt", "You answer for the whole", "- ada: ada", "LAGE-1 is yours to do", "LAGE-2 Skrovet: done", "\"name\": \"board\""] {
        assert!(sent.contains(t), "{t}");
    }

    // The user is not content.
    home.say(&g, 1, &Who::User, "say: Nu är den blå.").unwrap();
    until("the answer", || board().issue(1)?.comments.iter().any(|c| c.text == "Nu är den blå.").then_some(())).await;
    until("the look at it", || (status(&board(), 1) == Some(Status::Review)).then_some(())).await;
    home.change_issue(&g, 1, &Who::User, Change { status: Some(Status::Done), ..Change::default() }).unwrap();

    // In the chat everybody is called, and says something.
    home.say(&g, 0, &Who::User, "@alla\nsay: Här!").unwrap();
    until("all of them", || (board().chat.comments.iter().filter(|c| c.text == "Här!").count() == members.len()).then_some(())).await;

    // Many at the same time.
    for a in members {
        new(a, "slow", Some(a));
    }
    let most = until("five at once", || {
        let n = board().issues.iter().filter(|i| !i.working.is_empty()).count();
        (n >= 5).then_some(n)
    });
    assert!(most.await <= work::TOGETHER);
    until("the end of it", || board().issues[2..].iter().all(|i| i.status == Status::Review).then_some(())).await;
}
