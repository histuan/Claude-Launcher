// What must stay true when a sign-in is interrupted anywhere, on real temporary folders (F15 parts 1 and 3).
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::disk::Disk;
use super::marker::{read, MarkerRead, State};
use super::test_world::{owner, profile, World};
use super::{refuses, Action, SignIn};
use crate::api::{Account, ActionError, SignInStatus};

const DISK_FULL: i32 = 112;
const ACCESS_DENIED: i32 = 5;

#[derive(Debug, Clone, Copy)]
struct Scenario {
    is_new: bool,
    main: bool,
    other_drive: bool,
}

fn build(s: Scenario) -> World {
    let world = World::new("cut");
    world.disk.faults.profiles_on_other_drive.set(s.other_drive);
    if !s.main {
        fs::remove_dir_all(&world.slot).unwrap();
    }
    if s.is_new {
        world
    } else {
        world.with_card()
    }
}

/// True at every moment, even with the launcher dead.
fn nothing_lost(world: &World, s: Scenario, when: &str) {
    if s.main {
        let main = world.copies_of("MAIN");
        assert_eq!(main.len(), 1, "{when}: the Main profile, once: {main:?}");
        assert_eq!(owner(&main[0]).as_deref(), Some("MAIN"), "{when}: whole");
        assert!(
            main[0] == world.slot || main[0] == world.stash() || main[0] == world.stash_v1(),
            "{when}: Main ended up in {main:?}"
        );
    }
    if !s.is_new {
        let whole = |who: &str| {
            world
                .copies_of(who)
                .iter()
                .any(|dir| owner(dir).as_deref() == Some(who))
        };
        assert!(
            owner(&world.card).as_deref() == Some("NEW") || whole("OLD"),
            "{when}: the card's previous session is gone before the new one is in place"
        );
    }
}

/// True once a start finished its recovery.
fn all_settled(world: &World, s: Scenario, when: &str) {
    nothing_lost(world, s, when);
    assert_eq!(
        read(&world.paths),
        MarkerRead::Missing,
        "{when}: {:?}",
        world.log.borrow()
    );
    if s.main {
        assert_eq!(
            owner(&world.slot).as_deref(),
            Some("MAIN"),
            "{when}: back in place"
        );
    }
    assert!(!world.stash().exists() && !world.stash_v1().exists());
    assert!(
        !Path::new(&world.paths.stash_root()).exists(),
        "{when}: empty folder left"
    );

    assert!(
        !Path::new(&world.paths.discard()).exists(),
        "{when}: copied session left"
    );
    let folders = world.profiles();
    let session = owner(&world.card);
    if session.as_deref() == Some("NEW") {
        assert_eq!(
            world.copies_of("NEW"),
            std::slice::from_ref(&world.card),
            "{when}: the new session is also somewhere else"
        );
    }
    match world.saved_card() {
        Some(signed_in) => {
            assert_eq!(folders, ["work"], "{when}: nothing left beside the card");
            match session.as_deref() {
                Some("NEW") => assert_eq!(signed_in, Some(true), "{when}"),
                Some("OLD") => {
                    assert!(!s.is_new, "{when}");
                    assert_eq!(signed_in, Some(false), "{when}: not the new session");
                }
                other => panic!("{when}: the card's folder is not whole: {other:?}"),
            }
        }
        None => assert!(
            folders.is_empty(),
            "{when}: a folder without a card: {folders:?}"
        ),
    }
}

fn die_after(world: &World, changes: usize) {
    world.disk.faults.allowed.set(Some(changes));
    world.disk.faults.died.set(false);
}

fn died(world: &World) -> bool {
    world.disk.faults.allowed.set(None);
    world.disk.faults.died.replace(false)
}

/// Stops after each change of `run`, then after each change of the recovery that follows, then lets it finish.
fn cut_everywhere(
    name: &str,
    s: Scenario,
    make: impl Fn() -> World + Sync,
    run: impl Fn(&World) + Sync,
) {
    const NEVER: usize = 10_000;
    let whole = make();
    die_after(&whole, NEVER);
    run(&whole);
    let changes = NEVER - whole.disk.faults.allowed.get().unwrap();
    assert!(changes > 5, "{name}: only {changes} changes to cut");

    let one = |first: usize| {
        for second in 0..NEVER {
            let world = make();
            die_after(&world, first);
            run(&world);
            assert_eq!(died(&world), first < changes);
            let when = format!("{name} {s:?}, cut after {first} then {second}");
            nothing_lost(&world, s, &when);

            die_after(&world, second);
            world.startup();
            let second_died = died(&world);
            nothing_lost(&world, s, &when);

            world.startup();
            all_settled(&world, s, &when);
            if !second_died {
                break;
            }
        }
    };
    let next = AtomicUsize::new(0);
    std::thread::scope(|threads| {
        for _ in 0..4 {
            threads.spawn(|| loop {
                let first = next.fetch_add(1, Ordering::Relaxed);
                if first > changes {
                    break;
                }
                one(first);
            });
        }
    });
}

fn cut_the_sign_in(is_new: bool, main: bool, other_drive: bool) {
    let s = Scenario {
        is_new,
        main,
        other_drive,
    };
    cut_everywhere(
        "sign-in",
        s,
        || build(s),
        |world| {
            world.sign_in(is_new);
        },
    );
}

#[test]
fn cut_anywhere_new_account() {
    cut_the_sign_in(true, true, false);
}

#[test]
fn cut_anywhere_sign_in_again() {
    cut_the_sign_in(false, true, false);
}

#[test]
fn cut_anywhere_no_main_before() {
    cut_the_sign_in(true, false, false);
    cut_the_sign_in(false, false, false);
}

#[test]
fn cut_anywhere_new_account_on_another_drive() {
    cut_the_sign_in(true, true, true);
}

#[test]
fn cut_anywhere_sign_in_again_on_another_drive() {
    cut_the_sign_in(false, true, true);
}

#[test]
fn cut_anywhere_other_drive_no_main_before() {
    cut_the_sign_in(false, false, true);
}

/// The session cannot be moved to the card, and the launcher is also closed while it puts everything back.
#[test]
fn cut_anywhere_undoing_a_failed_move() {
    let same_drive = ("move", r"Claude-Data\claude_x");
    for (is_new, other_drive, fault) in [
        (false, false, same_drive),
        (true, false, same_drive),
        (false, true, ("copy file", "owner.txt")),
        (false, true, ("move", ".launcher-new")),
    ] {
        let s = Scenario {
            is_new,
            main: true,
            other_drive,
        };
        cut_everywhere(
            "failed move",
            s,
            || build(s),
            |world| {
                let start = |f: &SignIn| {
                    f.set_aside_main(&world.slot_text(), world.account(is_new), true, 1)
                };
                let Ok(marker) = world.flow(start) else {
                    return;
                };
                profile(&world.slot, "NEW");
                let (kind, place) = fault;
                *world.disk.faults.fail.borrow_mut() = Some((kind, place.into(), DISK_FULL));
                world.flow(|f| f.adopt(marker));
                *world.disk.faults.fail.borrow_mut() = None;
            },
        );
    }
}

/// The states a 1.0.x launcher can leave behind (F15 part 2), each recovered with a cut after every change.
#[test]
fn cut_anywhere_recovering_a_1_0_x_sign_in() {
    for is_new in [true, false] {
        for state in ["S1", "S2", "S2-empty", "S4", "S5", "S6", "S7"] {
            if state == "S4" && is_new {
                continue;
            }
            let s = Scenario {
                is_new,
                main: true,
                other_drive: false,
            };
            let make = || {
                let world = build(s);
                let marker = world.marker_v1(is_new, true);
                let adopted = matches!(state, "S6" | "S7");
                world.save_marker(
                    &marker,
                    if adopted {
                        State::Adopted
                    } else {
                        State::SigningIn
                    },
                );
                if state != "S1" {
                    fs::rename(&world.slot, world.stash_v1()).unwrap();
                }
                if matches!(state, "S4" | "S5" | "S6" | "S7") && !is_new {
                    fs::rename(&world.card, world.beside_card(".launcher-old")).unwrap();
                }
                match state {
                    "S2" | "S4" => profile(&world.slot, "NEW"),
                    "S5" | "S6" | "S7" => profile(&world.card, "NEW"),
                    _ => {}
                }
                if state == "S7" {
                    fs::rename(world.stash_v1(), &world.slot).unwrap();
                }
                world
            };
            let run = |world: &World| {
                world.startup();
            };
            for first in 0.. {
                let world = make();
                die_after(&world, first);
                run(&world);
                let cut = died(&world);
                let when = format!("1.0.x {state} is_new={is_new}, cut after {first}");
                nothing_lost(&world, s, &when);
                world.startup();
                all_settled(&world, s, &when);
                let session = owner(&world.card);
                match state {
                    // T10: moved before the crash, so it is finished, never "cancelled" with a folder left.
                    "S5" | "S6" | "S7" => assert_eq!(session.as_deref(), Some("NEW"), "{when}"),
                    _ if is_new => assert_eq!(session, None, "{when}"),
                    _ => assert_eq!(session.as_deref(), Some("OLD"), "{when}"),
                }
                if !cut {
                    break;
                }
            }
        }
    }
}

#[test]
fn a_finished_sign_in_leaves_the_card_signed_in_and_main_back() {
    for (is_new, other_drive) in [(true, false), (false, false), (true, true), (false, true)] {
        let s = Scenario {
            is_new,
            main: true,
            other_drive,
        };
        let world = build(s);
        let status = world.sign_in(is_new);
        assert!(
            matches!(&status, Some(SignInStatus::Done { account }) if account.id == "work"),
            "{status:?} {:?}",
            world.log.borrow()
        );
        assert_eq!(owner(&world.card).as_deref(), Some("NEW"));
        assert_eq!(world.saved_card(), Some(Some(true)));
        all_settled(&world, s, "done");
    }
}

// T1: a marker without the set-aside folder means the slot holds the Main profile itself.
#[test]
fn without_the_set_aside_folder_the_slot_is_never_moved_or_deleted() {
    for state in [State::SigningIn, State::Moving, State::Adopted] {
        for other_drive in [false, true] {
            let world = World::new("t1");
            world.disk.faults.profiles_on_other_drive.set(other_drive);
            world.save_marker(&world.marker(true, true), state);
            assert_eq!(world.startup(), None);
            assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"), "{state:?}");
            assert!(!world.card.exists());
            assert_eq!(read(&world.paths), MarkerRead::Missing);
            assert_eq!(
                world.programs.closed.get(),
                0,
                "nothing to move: Claude stays open"
            );
        }
    }

    let world = World::new("t1-adopt");
    let marker = world.marker(true, true);
    world.save_marker(&marker, State::SigningIn);
    let status = world.flow(|f| f.adopt(marker));
    assert_eq!(status, SignInStatus::Failed { stash_path: None });
    assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"));
    assert!(!world.card.exists());
}

// A folder that shows up where there was no Main profile may be one the person started using since.
#[test]
fn a_folder_that_may_be_a_new_main_profile_is_not_deleted() {
    for state in [State::SigningIn, State::Moving, State::Adopted] {
        let world = World::new("new-main");
        world.disk.faults.profiles_on_other_drive.set(true);
        let marker = world.marker(true, false);
        world.save_marker(&marker, state);
        if state != State::SigningIn {
            profile(&world.card, "NEW");
        }
        world.startup();
        assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"), "{state:?}");
        assert_eq!(read(&world.paths), MarkerRead::Missing);
        assert_eq!(world.programs.closed.get(), 0, "its Claude stays open");
    }
}

/// Stopped between the session leaving the Main folder and reaching the card, and then the person used Claude.
#[test]
fn a_new_main_profile_is_not_taken_for_the_session_being_copied() {
    let world = World::new("new-main-copy");
    world.disk.faults.profiles_on_other_drive.set(true);
    let marker = world.marker(true, false);
    world.save_marker(&marker, State::Moving);
    profile(&world.beside_card(".launcher-new"), "NEW");
    profile(Path::new(&world.paths.discard()), "NEW");
    assert_eq!(world.startup(), None);
    assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"));
    assert_eq!(world.copies_of("NEW"), std::slice::from_ref(&world.card));
    assert_eq!(world.saved_card(), Some(Some(true)));
    assert_eq!(world.programs.closed.get(), 0);

    // One left from another sign-in never stands for the next one.
    let world = World::new("stale-discard");
    world.disk.faults.profiles_on_other_drive.set(true);
    profile(Path::new(&world.paths.discard()), "STALE");
    assert!(matches!(
        world.sign_in(true),
        Some(SignInStatus::Done { .. })
    ));
    assert_eq!(owner(&world.card).as_deref(), Some("NEW"));
    assert!(world.copies_of("STALE").is_empty());
}

// T4: the move fails for good, on the same drive and in the middle of a copy.
#[test]
fn a_failed_move_puts_the_previous_session_back() {
    for (other_drive, kind, place) in [
        (false, "move", r"Claude-Data\claude_x"),
        (true, "copy file", "Cookies"),
        (true, "move", ".launcher-new"),
    ] {
        let s = Scenario {
            is_new: false,
            main: true,
            other_drive,
        };
        let world = build(s);
        let marker = world
            .flow(|f| f.set_aside_main(&world.slot_text(), world.account(false), true, 1))
            .unwrap();
        profile(&world.slot, "NEW");
        *world.disk.faults.fail.borrow_mut() = Some((kind, place.into(), DISK_FULL));
        let status = world.flow(|f| f.adopt(marker));
        assert_eq!(
            status,
            SignInStatus::Failed { stash_path: None },
            "{kind} {place}: {:?}",
            world.log.borrow()
        );
        assert_eq!(owner(&world.card).as_deref(), Some("OLD"));
        all_settled(&world, s, "failed move");
    }
}

// T5: with both folders there and no proof that the new session arrived, neither is deleted.
#[test]
fn a_previous_session_beside_the_card_is_kept_without_proof() {
    for version in [1, 2] {
        let world = World::new("t5").with_card();
        profile(&world.beside_card(".launcher-old"), "OLDER");
        let marker = if version == 1 {
            world.marker_v1(false, true)
        } else {
            world.marker(false, true)
        };
        world.save_marker(&marker, State::SigningIn);
        fs::create_dir_all(world.paths.stash_root()).unwrap();
        fs::rename(&world.slot, &marker.stash).unwrap();
        profile(&world.slot, "NEW");
        assert_eq!(world.startup(), None);
        assert_eq!(owner(&world.card).as_deref(), Some("OLD"));
        assert_eq!(
            owner(&world.beside_card(".launcher-old")).as_deref(),
            Some("OLDER")
        );
        assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"));
    }
}

#[test]
fn a_leftover_previous_session_does_not_block_or_confuse_the_next_sign_in() {
    // Fails: the most recent one goes back. Works: all of them go.
    for fails in [true, false] {
        let world = World::new("leftover").with_card();
        profile(&world.beside_card(".launcher-old"), "OLDER");
        let marker = world
            .flow(|f| f.set_aside_main(&world.slot_text(), world.account(false), true, 1))
            .unwrap();
        profile(&world.slot, "NEW");
        if fails {
            *world.disk.faults.fail.borrow_mut() =
                Some(("move", r"Claude-Data\claude_x".into(), DISK_FULL));
        }
        world.flow(|f| f.adopt(marker));
        if fails {
            assert_eq!(owner(&world.card).as_deref(), Some("OLD"));
            assert_eq!(world.profiles(), ["work", "work.launcher-old"]);
        } else {
            assert_eq!(owner(&world.card).as_deref(), Some("NEW"));
            assert_eq!(world.profiles(), ["work"]);
        }
    }
}

// T9: the config cannot be written once.
#[test]
fn a_card_that_could_not_be_saved_is_saved_at_the_next_start() {
    let world = World::new("t9");
    world.fail_save.set(true);
    let status = world.sign_in(true);
    assert_eq!(status, Some(SignInStatus::Failed { stash_path: None }));
    assert_eq!(world.saved_card(), None);
    assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"));
    assert!(
        matches!(read(&world.paths), MarkerRead::Valid(m) if m.state == State::Adopted),
        "the marker stays"
    );
    assert!(world.startup().unwrap().body.contains("Open the launcher"));

    world.fail_save.set(false);
    assert_eq!(world.startup(), None);
    assert_eq!(world.saved_card(), Some(Some(true)));
    assert_eq!(read(&world.paths), MarkerRead::Missing);
}

// T13: "could not tell" and "still running" stop everything, with the marker and the folders as they were.
#[test]
fn programs_that_may_be_running_stop_the_recovery() {
    let blocked: [(Result<bool, String>, Result<bool, String>); 4] = [
        (Err("no process list".into()), Ok(false)),
        (Ok(false), Ok(false)),
        (Ok(true), Err("no process list".into())),
        (Ok(true), Ok(true)),
    ];
    for (close, in_use) in blocked {
        for state in [State::SigningIn, State::Moving, State::Adopted] {
            let world = World::new("t13");
            let marker = world
                .flow(|f| f.set_aside_main(&world.slot_text(), world.account(true), true, 1))
                .unwrap();
            let session = if state == State::Adopted {
                &world.card
            } else {
                &world.slot
            };
            profile(session, "NEW");
            world.save_marker(&marker, state);
            *world.programs.close.borrow_mut() = close.clone();
            *world.programs.in_use.borrow_mut() = in_use.clone();

            let notice = world.startup().expect("the person is told");
            assert!(
                notice.body.contains(&*world.stash().to_string_lossy()),
                "{notice:?}"
            );
            assert_eq!(owner(&world.stash()).as_deref(), Some("MAIN"));
            assert_eq!(owner(session).as_deref(), Some("NEW"));
            assert!(matches!(read(&world.paths), MarkerRead::Valid(m) if m.state == state));
        }
    }
}

// T14: nothing is touched, and the person learns where the Main profile is.
#[test]
fn a_set_aside_main_without_a_usable_marker_is_shown_and_left_alone() {
    for old_place in [true, false] {
        for marker in [None, Some(""), Some("{\"version\":9}")] {
            let world = World::new("t14");
            let stash = if old_place {
                world.stash_v1()
            } else {
                world.stash()
            };
            fs::create_dir_all(stash.parent().unwrap()).unwrap();
            fs::rename(&world.slot, &stash).unwrap();
            profile(&world.slot, "BLANK");
            let file = world.paths.marker_file();
            if let Some(text) = marker {
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(&file, text).unwrap();
            }

            let notice = world.startup().expect("the person is told");
            assert!(
                notice.body.contains(&*stash.to_string_lossy()),
                "{notice:?}"
            );
            assert_eq!(
                notice.body.contains(&*file.to_string_lossy()),
                marker.is_some()
            );
            let place = format!("to:\n{}\n", world.slot_text());
            assert!(notice.body.contains(&place), "{notice:?}");
            assert_eq!(owner(&stash).as_deref(), Some("MAIN"));
            assert_eq!(owner(&world.slot).as_deref(), Some("BLANK"));
            assert_eq!(fs::read_to_string(&file).ok().as_deref(), marker);
            assert_eq!(world.asked.get(), 0);

            let start =
                world.flow(|f| f.set_aside_main(&world.slot_text(), world.account(true), true, 1));
            assert_eq!(start, Err(ActionError::Pending), "never written over");
        }
    }
}

// T16, for a marker that names a folder of someone else.
#[test]
fn a_card_folder_outside_claude_profiles_is_never_touched() {
    let world = World::new("t16");
    let outside = world.root.join("User").join("Documents").join("work");
    profile(&outside, "PERSONAL");
    let mut marker = world.marker(false, true);
    marker.account.profile_dir = outside.to_string_lossy().into_owned();
    for state in [State::SigningIn, State::Moving, State::Adopted] {
        world.save_marker(&marker, state);
        assert!(world.startup().is_some());
        assert_eq!(owner(&outside).as_deref(), Some("PERSONAL"));
        assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"));
    }
    let start = world.flow(|f| {
        f.set_aside_main(&world.slot_text(), marker.account.clone(), true, 1)
            .map(|_| ())
    });
    assert_eq!(start, Err(ActionError::Folder));
}

#[test]
fn a_start_that_cannot_go_on_moves_nothing() {
    let try_start = |world: &World, is_new: bool| {
        world.flow(|f| {
            f.set_aside_main(&world.slot_text(), world.account(is_new), true, 1)
                .map(|_| ())
        })
    };
    let untouched = |world: &World| {
        assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"));
        assert!(!world.stash().exists());
        assert_eq!(read(&world.paths), MarkerRead::Missing);
    };

    let other_drive = World::new("start-drive");
    other_drive.disk.faults.main_on_other_drive.set(true);
    assert_eq!(try_start(&other_drive, true), Err(ActionError::Folder));
    assert!(!Path::new(&other_drive.paths.stash_root()).exists());
    untouched(&other_drive);

    let in_use = World::new("start-in-use");
    *in_use.programs.in_use.borrow_mut() = Ok(true);
    assert_eq!(try_start(&in_use, true), Err(ActionError::ProfileInUse));
    untouched(&in_use);

    let taken = World::new("start-taken").with_card();
    assert_eq!(try_start(&taken, true), Err(ActionError::Folder));
    assert_eq!(owner(&taken.card).as_deref(), Some("OLD"));
    untouched(&taken);

    for (kind, place) in [
        ("write", "login-pending"),
        ("move", "claude_x"),
        ("create folder", "main-profile"),
    ] {
        let world = World::new("start-fails");
        *world.disk.faults.fail.borrow_mut() = Some((kind, place.into(), ACCESS_DENIED));
        assert_eq!(
            try_start(&world, true),
            Err(ActionError::Folder),
            "{kind} {place}"
        );
        untouched(&world);
    }

    let waiting = World::new("start-pending");
    try_start(&waiting, true).unwrap();
    profile(&waiting.slot, "NEW");
    assert_eq!(try_start(&waiting, true), Err(ActionError::Pending));
    assert_eq!(owner(&waiting.stash()).as_deref(), Some("MAIN"));
}

#[test]
fn a_main_profile_that_is_nowhere_is_reported_and_the_marker_stays() {
    let world = World::new("nowhere");
    world.save_marker(&world.marker(true, true), State::SigningIn);
    fs::rename(&world.slot, world.root.join("moved-by-hand")).unwrap();
    let notice = world.startup().unwrap();
    assert!(
        notice.body.contains(&world.slot_text()) && notice.body.contains("neither"),
        "{notice:?}"
    );
    assert!(matches!(read(&world.paths), MarkerRead::Valid(_)));

    fs::rename(world.root.join("moved-by-hand"), &world.slot).unwrap();
    assert_eq!(world.startup(), None);
    assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"));
}

/// Opened without sharing, as a program does with a file it is using.
#[cfg(target_os = "windows")]
fn lock(file: &Path) -> fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(file)
        .unwrap()
}

#[cfg(target_os = "windows")]
#[test]
fn a_locked_file_keeps_everything_for_the_next_start() {
    let world = World::new("locked");
    world
        .flow(|f| f.set_aside_main(&world.slot_text(), world.account(true), true, 1))
        .unwrap();
    profile(&world.slot, "NEW");
    let locked = lock(&world.slot.join("Network").join("Cookies"));
    let notice = world.startup().unwrap();
    assert!(notice.body.contains(&*world.stash().to_string_lossy()));
    assert_eq!(owner(&world.stash()).as_deref(), Some("MAIN"));
    drop(locked);
    assert_eq!(world.startup(), None);
    assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"));
}

#[cfg(target_os = "windows")]
#[test]
fn a_file_locked_for_a_moment_is_waited_for() {
    let mut world = World::new("locked-briefly");
    world.disk.retry_for = Duration::from_secs(10);
    let locked = lock(&world.slot.join("owner.txt"));
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        drop(locked);
    });
    assert!(matches!(
        world.sign_in(true),
        Some(SignInStatus::Done { .. })
    ));
    release.join().unwrap();
}

#[cfg(target_os = "windows")]
#[test]
fn links_are_not_followed_and_read_only_or_deep_files_do_not_stop_it() {
    for other_drive in [false, true] {
        let world = World::new("odd-files");
        world.disk.faults.profiles_on_other_drive.set(other_drive);
        let personal = world.root.join("Personal");
        profile(&personal, "PERSONAL");
        let marker = world
            .flow(|f| f.set_aside_main(&world.slot_text(), world.account(true), true, 1))
            .unwrap();
        profile(&world.slot, "NEW");
        World::junction(&world.slot.join("link"), &personal);
        let deep = (0..12).fold(world.slot.clone(), |dir, _| {
            dir.join("a-folder-name-of-thirty-chars")
        });
        let deep = crate::claude::to_extended_length_path(&deep.to_string_lossy());
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("deep.txt"), "NEW").unwrap();
        let read_only = world.slot.join("read-only.txt");
        fs::write(&read_only, "NEW").unwrap();
        let mut permissions = fs::metadata(&read_only).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&read_only, permissions).unwrap();

        let status = world.flow(|f| f.adopt(marker));
        assert!(
            matches!(status, SignInStatus::Done { .. }),
            "{:?}",
            world.log.borrow()
        );
        assert_eq!(owner(&personal).as_deref(), Some("PERSONAL"));
        assert_eq!(owner(&world.card).as_deref(), Some("NEW"));
        assert!(world.card.join("read-only.txt").exists());
        let copied = (0..12).fold(world.card.clone(), |dir, _| {
            dir.join("a-folder-name-of-thirty-chars")
        });
        let copied = crate::claude::to_extended_length_path(&copied.to_string_lossy());
        assert!(copied.join("deep.txt").exists());
        // The standard library cannot delete it either.
        crate::claude::remove_tree_with(
            &crate::claude::to_extended_length_path(&world.card.to_string_lossy()),
            &mut |_| Ok(()),
        )
        .unwrap();
    }
}

#[test]
fn moving_a_folder_never_replaces_one_that_is_there() {
    let world = World::new("no-replace");
    let empty = world.root.join("Empty");
    fs::create_dir(&empty).unwrap();
    let mut disk = Disk::new();
    disk.retry_for = Duration::ZERO;
    assert!(disk
        .move_dir(&world.slot_text(), &empty.to_string_lossy())
        .is_err());
    assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"));
    assert!(disk
        .same_volume(&world.slot_text(), &world.paths.card_dir("work"))
        .unwrap());
}

#[test]
fn the_question_is_asked_only_while_the_sign_in_was_open() {
    for (state, asked) in [
        (State::SigningIn, 1),
        (State::Moving, 0),
        (State::Adopted, 0),
    ] {
        let world = World::new("ask");
        world.save_marker(&world.marker(true, true), state);
        world.startup();
        assert_eq!(world.asked.get(), asked, "{state:?}");
    }
}

// N3, N5 and T14.
#[test]
fn an_unfinished_sign_in_refuses_main_and_its_own_card() {
    let world = World::new("refuses").with_card();
    let accounts = world.config.current().accounts;
    let (main, work) = (&accounts[0], &accounts[1]);
    let home_dir = world.card.with_file_name("home");
    profile(&home_dir, "HOME");
    let mut home = work.clone();
    home.id = "home".into();
    home.profile_dir = Some(home_dir.to_string_lossy().into_owned());
    let refused = |account: &Account| {
        [Action::Open, Action::Close, Action::Remove].map(|a| refuses(&world.paths, a, account))
    };
    let (never, always) = ([false; 3], [true; 3]);

    assert_eq!(refused(main), never);
    assert_eq!(refused(work), never);

    world.save_marker(&world.marker(false, true), State::SigningIn);
    assert_eq!(refused(main), always);
    assert_eq!(refused(work), [true, false, true]);
    assert_eq!(refused(&home), never);

    fs::write(world.paths.marker_file(), "").unwrap();
    assert_eq!(refused(main), always);
    assert_eq!(
        refused(&home),
        [false, false, true],
        "it may be the marker's card"
    );
    fs::rename(&home_dir, world.card.with_file_name("home.launcher-old")).unwrap();
    assert_eq!(
        refused(&home),
        [true, false, true],
        "a blank profile would take its place"
    );

    fs::remove_file(world.paths.marker_file()).unwrap();
    fs::create_dir_all(world.paths.stash_root()).unwrap();
    fs::rename(&world.slot, world.stash()).unwrap();
    assert_eq!(refused(main), always, "set aside without a marker");
    assert_eq!(refused(&home), never);
}

#[test]
fn a_reopened_main_claude_stops_every_move() {
    // Also when the sign-in cannot go on and everything is put back.
    let world = World::new("reopened-undo");
    let marker = world
        .flow(|f| f.set_aside_main(&world.slot_text(), world.account(true), true, 1))
        .unwrap();
    profile(&world.slot, "NEW");
    profile(&world.card, "SOMETHING");
    world.programs.main_running.set(true);
    world.flow(|f| f.adopt(marker));
    assert_eq!(owner(&world.slot).as_deref(), Some("NEW"));

    let world = World::new("reopened").with_card();
    world.programs.main_running.set(true);
    let start = world.flow(|f| f.set_aside_main(&world.slot_text(), world.account(false), true, 1));
    assert_eq!(start, Err(ActionError::ProfileInUse));

    world.programs.main_running.set(false);
    let marker = world
        .flow(|f| f.set_aside_main(&world.slot_text(), world.account(false), true, 1))
        .unwrap();
    profile(&world.slot, "NEW");
    world.programs.main_running.set(true);
    world.flow(|f| f.adopt(marker));
    assert_eq!(owner(&world.slot).as_deref(), Some("NEW"));
    assert_eq!(owner(&world.stash()).as_deref(), Some("MAIN"));
    assert!(world.startup().is_some());
    assert_eq!(owner(&world.slot).as_deref(), Some("NEW"));

    world.programs.main_running.set(false);
    assert_eq!(world.startup(), None);
    assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"));
}

/// A link, whole or broken, where the Main profile should be waiting proves nothing.
#[cfg(target_os = "windows")]
#[test]
fn a_link_in_place_of_the_set_aside_folder_never_deletes_the_main_profile() {
    for broken in [true, false] {
        for old_place in [true, false] {
            let world = World::new("stash-link");
            let elsewhere = Path::new(&world.paths.local_appdata).join("Elsewhere");
            fs::create_dir(&elsewhere).unwrap();
            let (marker, stash) = if old_place {
                (world.marker_v1(true, true), world.stash_v1())
            } else {
                (world.marker(true, true), world.stash())
            };
            fs::create_dir_all(stash.parent().unwrap()).unwrap();
            World::junction(&stash, &elsewhere);
            if broken {
                fs::remove_dir(&elsewhere).unwrap();
            }
            for state in [State::SigningIn, State::Adopted] {
                world.save_marker(&marker, state);
                assert!(world.startup().is_some(), "the person is told");
                assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"));
            }
            fs::remove_dir(&stash).unwrap();
        }
    }
}

/// 1.0.x stopped before the move, with folders left by an earlier problem that only look like a finished move.
#[test]
fn folders_older_than_a_1_0_x_sign_in_are_not_its_session() {
    let world = World::new("v1-leftover").with_card();
    profile(&world.beside_card(".launcher-old"), "OLDER");
    world.save_marker(&world.marker_v1(false, true), State::SigningIn);
    fs::rename(&world.slot, world.stash_v1()).unwrap();
    assert_eq!(world.startup(), None);
    assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"));
    assert_eq!(world.saved_card(), Some(Some(false)));
    assert_eq!(world.profiles(), ["work", "work.launcher-old"]);

    let world = World::new("v1-leftover-new");
    profile(&world.card, "OLDER");
    let mut marker = world.marker_v1(true, true);
    marker.started_at = u64::MAX;
    world.save_marker(&marker, State::SigningIn);
    assert_eq!(world.startup(), None);
    assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"));
    assert_eq!(world.saved_card(), None);
    assert_eq!(owner(&world.card).as_deref(), Some("OLDER"));
}

/// 1.0.x copies straight into the card's folder when it is on another drive, so that folder may be half a session.
#[test]
fn half_a_copy_by_1_0_x_is_never_taken_for_the_session() {
    for (is_new, stashed) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut world = World::new("v1-half");
        if !is_new {
            world = world.with_card();
        }
        let marker = world.marker_v1(is_new, stashed);
        world.save_marker(&marker, State::SigningIn);
        if stashed {
            fs::rename(&world.slot, world.stash_v1()).unwrap();
        } else {
            fs::remove_dir_all(&world.slot).unwrap();
        }
        profile(&world.slot, "NEW");
        if !is_new {
            fs::rename(&world.card, world.beside_card(".launcher-old")).unwrap();
        }
        fs::create_dir_all(&world.card).unwrap();
        fs::write(world.card.join("owner.txt"), "NEW").unwrap();

        assert_eq!(world.startup(), None);
        assert_eq!(world.asked.get(), 1);
        assert_eq!(world.saved_card(), (!is_new).then_some(Some(false)));
        if stashed {
            assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"));
        }
        if !is_new {
            assert_eq!(world.copies_of("OLD").len(), 1);
        }
    }
}

#[cfg(target_os = "windows")]
#[test]
fn a_broken_link_in_the_card_does_not_block_a_1_0_x_recovery() {
    let world = World::new("v1-card-link");
    world.save_marker(&world.marker_v1(true, true), State::SigningIn);
    fs::rename(&world.slot, world.stash_v1()).unwrap();
    let gone = world.root.join("Gone");
    fs::create_dir(&gone).unwrap();
    fs::create_dir_all(world.card.parent().unwrap()).unwrap();
    World::junction(&world.card, &gone);
    fs::remove_dir(&gone).unwrap();
    assert_eq!(world.startup(), None);
    assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"));
    fs::remove_dir(&world.card).unwrap();
}

#[test]
fn a_session_moved_by_1_0_x_is_not_asked_about_and_waits_for_programs() {
    let world = World::new("v1-moved");
    world.save_marker(&world.marker_v1(true, true), State::SigningIn);
    fs::rename(&world.slot, world.stash_v1()).unwrap();
    profile(&world.card, "NEW");
    *world.programs.close.borrow_mut() = Ok(false);
    let before = fs::read(world.paths.marker_file()).unwrap();
    assert!(world.startup().is_some());
    assert_eq!(fs::read(world.paths.marker_file()).unwrap(), before);

    *world.programs.close.borrow_mut() = Ok(true);
    assert_eq!(world.startup(), None);
    assert_eq!(world.saved_card(), Some(Some(true)));
    assert_eq!(world.asked.get(), 0);
}

#[cfg(target_os = "windows")]
#[test]
fn a_disconnected_drive_is_an_error_and_a_moved_claude_data_is_not() {
    let world = World::new("drives");
    let gone = world.root.join("Gone");
    fs::create_dir(&gone).unwrap();
    let profiles = world.card.parent().unwrap();
    World::junction(profiles, &gone);
    fs::remove_dir(&gone).unwrap();
    let card = world.card.to_string_lossy();
    assert!(world.disk.same_volume(&world.slot_text(), &card).is_err());
    fs::remove_dir(profiles).unwrap();

    // The person keeps Claude's data outside %LOCALAPPDATA%: nothing to warn about, and Main opens.
    let claude_data = world.slot.parent().unwrap();
    let moved = world.root.join("Moved");
    fs::rename(claude_data, &moved).unwrap();
    World::junction(claude_data, &moved);
    assert_eq!(world.startup(), None);
    let main = &world.config.current().accounts[0];
    assert!(!refuses(&world.paths, Action::Open, main));
    fs::remove_dir(claude_data).unwrap();

    // The launcher's own folder cannot be checked: say so, and keep Main closed.
    let root = world.paths.stash_root();
    fs::create_dir_all(Path::new(&root).parent().unwrap()).unwrap();
    World::junction(Path::new(&root), &moved);
    assert!(world.startup().unwrap().title.contains("Could not check"));
    assert!(refuses(&world.paths, Action::Open, main));
    fs::remove_dir(&root).unwrap();
}

/// The cards are on a drive that is disconnected at the next start: "could not look" is not "nothing is there".
#[cfg(target_os = "windows")]
#[test]
fn a_disconnected_drive_keeps_the_sign_in_for_when_it_is_back() {
    for (state, v1, discarded) in [
        (State::SigningIn, true, false),
        (State::SigningIn, false, false),
        (State::Moving, false, false),
        (State::Moving, false, true),
        (State::Adopted, false, false),
    ] {
        let when = format!("{state:?}, 1.0.x {v1}, discard {discarded}");
        let world = World::new("drive-away").with_card();
        world.disk.faults.profiles_on_other_drive.set(true);
        let marker = if v1 {
            world.marker_v1(false, true)
        } else {
            world.marker(false, true)
        };
        world.save_marker(&marker, state);
        fs::rename(&world.card, world.beside_card(".launcher-old")).unwrap();
        if state == State::Adopted {
            profile(&world.card, "NEW");
        } else {
            fs::create_dir_all(Path::new(&marker.stash).parent().unwrap()).unwrap();
            fs::rename(&world.slot, &marker.stash).unwrap();
            profile(&world.slot, "NEW");
        }
        if discarded {
            profile(&world.beside_card(".launcher-new"), "NEW");
            fs::rename(&world.slot, world.paths.discard()).unwrap();
        }

        let profiles = world.card.parent().unwrap();
        let (drive, away) = (world.root.join("Drive"), world.root.join("Away"));
        fs::rename(profiles, &drive).unwrap();
        World::junction(profiles, &drive);
        fs::rename(&drive, &away).unwrap();
        let before = fs::read(world.paths.marker_file()).unwrap();
        for _ in 0..2 {
            let notice = world.startup().expect("the person is told");
            assert_eq!(world.asked.get(), 0, "{when}: nothing to restore yet");
            assert!(
                notice.body.contains("connect the drive"),
                "{when}: {notice:?}"
            );
            assert_eq!(
                fs::read(world.paths.marker_file()).unwrap(),
                before,
                "{when}"
            );
            assert_eq!(world.copies_of("MAIN").len(), 1, "{when}");
            assert_eq!(world.copies_of("OLD").len(), 1, "{when}");
            assert!(!world.copies_of("NEW").is_empty(), "{when}");
        }

        fs::rename(&away, &drive).unwrap();
        assert_eq!(world.startup(), None, "{when}");
        let finished = state != State::SigningIn;
        assert_eq!(world.saved_card(), Some(Some(finished)), "{when}");
        assert_eq!(
            owner(&world.card).as_deref(),
            Some(if finished { "NEW" } else { "OLD" }),
            "{when}"
        );
        assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"), "{when}");
        assert_eq!(read(&world.paths), MarkerRead::Missing, "{when}");
        fs::remove_dir(profiles).unwrap();
    }
}

#[cfg(target_os = "windows")]
#[test]
fn a_leftover_copy_in_use_does_not_hold_up_a_normal_start() {
    let mut world = World::new("discard-locked");
    world.disk.retry_for = Duration::from_secs(5);
    let discard = world.paths.discard();
    profile(Path::new(&discard), "NEW");
    let file = lock(&Path::new(&discard).join("owner.txt"));
    let started = std::time::Instant::now();
    assert_eq!(world.startup(), None);
    assert!(started.elapsed() < Duration::from_secs(2));
    drop(file);
    assert_eq!(world.startup(), None);
    assert!(!Path::new(&discard).exists());
}

#[test]
fn the_place_of_a_set_aside_folder_does_not_depend_on_letter_case() {
    let world = World::new("case");
    let folder = format!("{}.Launcher-Stash", world.slot_text()).replace("claude_x", "Claude_X");
    let place = world.slot_text().replace("claude_x", "Claude_X");
    assert_eq!(
        super::with_places(&world.paths, std::slice::from_ref(&folder)),
        [(folder, Some(place))]
    );
}

/// The last rename on the cards' drive was lost in a power cut, or someone deleted the card's folder.
#[test]
fn a_finished_sign_in_without_its_folder_gives_the_previous_session_back() {
    for (main_back, partial) in [(true, true), (true, false), (false, true), (false, false)] {
        let when = format!("Main back {main_back}, partial {partial}");
        let world = World::new("adopted-no-card").with_card();
        world.disk.faults.profiles_on_other_drive.set(true);
        let marker = world.marker(false, true);
        world.save_marker(&marker, State::Adopted);
        fs::rename(&world.card, world.beside_card(".launcher-old")).unwrap();
        profile(Path::new(&world.paths.discard()), "NEW");
        if partial {
            profile(&world.beside_card(".launcher-new"), "NEW");
        }
        if !main_back {
            fs::create_dir_all(Path::new(&marker.stash).parent().unwrap()).unwrap();
            fs::rename(&world.slot, &marker.stash).unwrap();
        }

        assert_eq!(world.startup(), None, "{when}");
        let s = Scenario {
            is_new: false,
            main: true,
            other_drive: true,
        };
        all_settled(&world, s, &when);
        assert_eq!(owner(&world.card).as_deref(), Some("OLD"), "{when}");
        assert!(world.copies_of("NEW").is_empty(), "{when}");
    }
}

#[cfg(target_os = "windows")]
#[test]
fn a_sign_in_does_not_start_while_the_accounts_drive_is_disconnected() {
    for is_new in [true, false] {
        let world = World::new("start-drive-away");
        let profiles = world.card.parent().unwrap();
        let gone = world.root.join("Gone");
        fs::create_dir(&gone).unwrap();
        World::junction(profiles, &gone);
        fs::remove_dir(&gone).unwrap();
        let start =
            world.flow(|f| f.set_aside_main(&world.slot_text(), world.account(is_new), true, 1));
        assert_eq!(start, Err(ActionError::Folder));
        assert_eq!(owner(&world.slot).as_deref(), Some("MAIN"));
        assert_eq!(read(&world.paths), MarkerRead::Missing);
        fs::remove_dir(profiles).unwrap();
    }
}

/// Every mix of marker and folders, also the ones no known crash leaves behind.
#[test]
fn no_mix_of_marker_and_folders_loses_a_profile() {
    let mut mixes = Vec::new();
    for bits in 0..64_u32 {
        let on = |n: u32| bits & (1 << n) != 0;
        let (v1, is_new, stashed) = (on(0), on(1), on(2));
        let (old, partial, discard) = (on(3), on(4), on(5));
        for state in [State::SigningIn, State::Moving, State::Adopted] {
            // 1.0.x knows neither the state nor the folders.
            if v1 && (partial || discard || state == State::Moving) {
                continue;
            }
            for (slot, stash) in [
                (None, false),
                (Some("MAIN"), false),
                (Some("NEW"), false),
                (None, true),
                (Some("NEW"), true),
            ] {
                // With no Main profile at the start, what is in its place was made by the sign-in.
                if !stashed && (stash || slot == Some("MAIN")) {
                    continue;
                }
                for card in [None, Some("NEW"), Some("OLD")] {
                    if !(old && card == Some("OLD")) {
                        mixes.push((
                            (v1, is_new, stashed, state),
                            (slot, stash, card, old, partial, discard),
                        ));
                    }
                }
            }
        }
    }

    let one = |mix: usize| {
        let ((v1, is_new, stashed, state), (slot, stash, card, old, partial, discard)) = mixes[mix];
        let when = format!("{:?}", mixes[mix]);
        let world = World::new("mix");
        world.disk.faults.profiles_on_other_drive.set(discard);
        let marker = if v1 {
            world.marker_v1(is_new, stashed)
        } else {
            world.marker(is_new, stashed)
        };
        world.save_marker(&marker, state);
        if stash {
            fs::create_dir_all(Path::new(&marker.stash).parent().unwrap()).unwrap();
            fs::rename(&world.slot, &marker.stash).unwrap();
        } else {
            fs::remove_dir_all(&world.slot).unwrap();
        }
        let discarded = world.paths.discard();
        for (dir, who) in [
            (world.slot.clone(), slot),
            (world.card.clone(), card),
            (world.beside_card(".launcher-old"), old.then_some("OLD")),
            (world.beside_card(".launcher-new"), partial.then_some("NEW")),
            (discarded.into(), discard.then_some("NEW")),
        ] {
            if let Some(who) = who {
                profile(&dir, who);
            }
        }

        let had_main = stash || slot == Some("MAIN");
        let had_old = old || card == Some("OLD");
        for start in 1..=2 {
            world.startup();
            let whole = |who: &str| {
                let found = world.copies_of(who);
                found
                    .iter()
                    .filter(|dir| owner(dir).as_deref() == Some(who))
                    .count()
            };
            let card = owner(&world.card);
            assert_eq!(
                whole("MAIN"),
                usize::from(had_main),
                "start {start}: {when}"
            );
            assert!(
                !had_old || whole("OLD") == 1 || card.as_deref() == Some("NEW"),
                "start {start}: the previous session is gone: {when}"
            );
            assert!(
                world.saved_card() != Some(Some(true)) || card.is_some(),
                "start {start}: a card signed in to nothing: {when}"
            );
            if stashed && !stash && slot.is_some() {
                assert_eq!(owner(&world.slot).as_deref(), slot, "start {start}: {when}");
            }
        }
    };
    let next = AtomicUsize::new(0);
    std::thread::scope(|threads| {
        for _ in 0..4 {
            threads.spawn(|| loop {
                let mix = next.fetch_add(1, Ordering::Relaxed);
                if mix >= mixes.len() {
                    break;
                }
                one(mix);
            });
        }
    });
}
