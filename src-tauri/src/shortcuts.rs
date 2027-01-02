// Shortcuts that open one account (1.4.0): on the desktop, and in the list of the launcher's taskbar button.
// Both run `<launcher> --open <card id>` (src/open_request.rs): the name of a card can change, its id never does.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tauri::{AppHandle, Manager, State};
use windows::core::{Interface, Result, HSTRING};
use windows::Win32::Storage::EnhancedStorage::PKEY_Title;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    DestinationList, EnumerableObjectCollection, FOLDERID_Desktop, ICustomDestinationList,
    IShellLinkW, SHGetKnownFolderPath, SetCurrentProcessExplicitAppUserModelID, ShellLink,
    KF_FLAG_DEFAULT,
};

use crate::api::Account;
use crate::store::{self, ConfigStore, LauncherConfig};
use crate::text;

/// COM for one thread, released with it.
struct Com;

impl Com {
    fn start() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok()?;
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

/// COM needs a thread of its own: Tauri's may already use it in another mode.
fn with_com<T: Send + 'static>(
    run: impl FnOnce() -> std::result::Result<T, String> + Send + 'static,
) -> std::result::Result<T, String> {
    std::thread::spawn(move || {
        let _com = Com::start().map_err(|e| e.to_string())?;
        run()
    })
    .join()
    .map_err(|_| "The shortcut thread stopped".to_string())?
}

fn open_link(exe: &Path, id: &str, icon: &Path) -> Result<IShellLinkW> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(exe))?;
        link.SetArguments(&HSTRING::from(format!("--open {id}")))?;
        link.SetIconLocation(&HSTRING::from(icon), 0)?;
        if let Some(dir) = exe.parent() {
            link.SetWorkingDirectory(&HSTRING::from(dir))?;
        }
        Ok(link)
    }
}

/// Ids come from config.json, which anyone can edit: only a plain one goes on a command line.
fn usable(account: &Account) -> bool {
    store::is_account_id(&account.id)
}

fn card_name(account: &Account) -> &str {
    account.label.as_deref().unwrap_or(text::main_account())
}

// ---------- Taskbar list ----------

type Items = Vec<(String, String)>;

/// The list is only written when a card changed, by one thread at a time.
#[derive(Default)]
pub struct JumpList {
    wanted: Mutex<Items>,
    /// What Windows has. Locked while it is written.
    shown: Mutex<Items>,
}

fn lock(items: &Mutex<Items>) -> std::sync::MutexGuard<'_, Items> {
    items.lock().unwrap_or_else(|e| e.into_inner())
}

/// Windows joins the taskbar button and its list by this name; the installer puts the same one on the Start menu.
/// Debug builds have neither.
pub fn name_process(app_id: &str) {
    if !cfg!(debug_assertions) {
        let _ = unsafe { SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(app_id)) };
    }
}

fn jump_list_items(cfg: &LauncherConfig) -> Items {
    // One Antigravity card that nobody named is not worth a line.
    let several = cfg.antigravity.len() > 1;
    let antigravity = cfg
        .antigravity
        .iter()
        .filter(|a| several || a.label.is_some());
    cfg.accounts
        .iter()
        .filter(|a| usable(a))
        .map(|a| (a.id.clone(), card_name(a).to_string()))
        .chain(
            antigravity
                .filter(|a| usable(a))
                .map(|a| (a.id.clone(), format!("Antigravity: {}", card_name(a)))),
        )
        .collect()
}

/// Debug builds leave it alone: Windows keeps one list per app id, and it would point to them.
pub fn refresh_jump_list(app: &AppHandle, cfg: &LauncherConfig) {
    if cfg!(debug_assertions) {
        return;
    }
    let items = jump_list_items(cfg);
    let state = app.state::<JumpList>();
    if std::mem::replace(&mut *lock(&state.wanted), items.clone()) == items {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let app_id = app.config().identifier.clone();
        app.state::<JumpList>().bring_up_to_date(|items| {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            Com::start()
                .and_then(|_com| write_jump_list(&app_id, &exe, items))
                .map_err(|e| e.to_string())
        });
    });
}

impl JumpList {
    /// Always the newest items, even when an older thread gets here last.
    fn bring_up_to_date(&self, write: impl FnOnce(&Items) -> std::result::Result<(), String>) {
        let mut shown = lock(&self.shown);
        let items = lock(&self.wanted).clone();
        if *shown == items {
            return;
        }
        match write(&items) {
            Ok(()) => *shown = items,
            Err(err) => {
                eprintln!("Could not write the taskbar list: {err}");
                let mut wanted = lock(&self.wanted);
                if *wanted == items {
                    wanted.clone_from(&shown); // tried again the next time the cards are read
                }
            }
        }
    }
}

fn write_jump_list(app_id: &str, exe: &Path, items: &[(String, String)]) -> Result<()> {
    unsafe {
        let list: ICustomDestinationList =
            CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
        list.SetAppID(&HSTRING::from(app_id))?;
        let mut slots = 0;
        let _removed: IObjectArray = list.BeginList(&mut slots)?;
        let tasks: IObjectCollection =
            CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
        for (id, name) in items {
            let link = open_link(exe, id, exe)?;
            let properties: IPropertyStore = link.cast()?;
            properties.SetValue(&PKEY_Title, &PROPVARIANT::from(name.as_str()))?;
            properties.Commit()?;
            tasks.AddObject(&link)?;
        }
        list.AddUserTasks(&tasks)?;
        list.CommitList()
    }
}

// ---------- Desktop ----------

fn desktop_dir() -> Result<PathBuf> {
    unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None)?;
        let path = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast()));
        Ok(PathBuf::from(path?))
    }
}

/// A file name Windows accepts, still readable as the card's name.
fn file_stem(app: &str, name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                '-'
            } else {
                c
            }
        })
        .collect();
    // With the app in front it is never a reserved name (CON, NUL) nor empty.
    format!("{app} {}", clean.trim_matches([' ', '.']))
        .trim_end()
        .to_string()
}

/// Never over a file that is already there: an empty one keeps the name until the shortcut is saved.
fn reserve_path(dir: &Path, stem: &str) -> io::Result<PathBuf> {
    for n in 1..1000 {
        let path = dir.join(match n {
            1 => format!("{stem}.lnk"),
            n => format!("{stem} ({n}).lnk"),
        });
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => return Ok(path),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// An .ico with the card photo inside. Windows reads a PNG of up to 256 x 256 in it.
fn photo_icon(png: &[u8]) -> Option<Vec<u8>> {
    let size = |at: usize| Some(u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?));
    let (width, height) = (size(16)?, size(20)?);
    if !png.starts_with(b"\x89PNG\r\n\x1a\n")
        || png.get(12..16) != Some(b"IHDR")
        || !(1..=256).contains(&width)
        || !(1..=256).contains(&height)
    {
        return None;
    }
    let mut ico = vec![0, 0, 1, 0, 1, 0]; // one picture
    ico.extend([(width % 256) as u8, (height % 256) as u8, 0, 0, 1, 0, 32, 0]); // 0 = 256
    ico.extend((png.len() as u32).to_le_bytes());
    ico.extend(22u32.to_le_bytes()); // where the picture starts
    ico.extend(png);
    Some(ico)
}

/// The icon lives beside the photo, in the launcher's folder. None = use the launcher's own.
fn write_photo_icon(photos_dir: &Path, account: &Account) -> Option<PathBuf> {
    let png = fs::read(photos_dir.join(store::photo_file_name(&account.id)?)).ok()?;
    account.photo.as_ref()?;
    let path = photos_dir.join(format!("{}.ico", account.id));
    store::write_bytes_atomic(&path, &photo_icon(&png)?).ok()?;
    Some(path)
}

fn save_shortcut(
    exe: &Path,
    app: &str,
    account: &Account,
    icon: &Path,
    dir: &Path,
) -> Result<PathBuf> {
    let link = open_link(exe, &account.id, icon)?;
    let file = link.cast::<IPersistFile>()?;
    let path = reserve_path(dir, &file_stem(app, card_name(account)))?;
    if let Err(err) = unsafe { file.Save(&HSTRING::from(path.as_path()), true) } {
        let _ = fs::remove_file(&path);
        return Err(err);
    }
    Ok(path)
}

/// Puts a shortcut to this account on the desktop.
#[tauri::command(async)]
pub fn create_shortcut(
    store: State<'_, ConfigStore>,
    id: String,
) -> std::result::Result<(), String> {
    let cfg = store.current();
    let app = if cfg.is_antigravity(&id) {
        "Antigravity"
    } else {
        "Claude"
    };
    let account = cfg
        .find(&id)
        .filter(|a| usable(a))
        .cloned()
        .ok_or("No such account")?;
    let photos_dir = store.photos_dir().to_path_buf();
    with_com(move || {
        let exe = std::env::current_exe().map_err(|e: io::Error| e.to_string())?;
        let icon = write_photo_icon(&photos_dir, &account).unwrap_or_else(|| exe.clone());
        let desktop = desktop_dir().map_err(|e| e.to_string())?;
        save_shortcut(&exe, app, &account, &icon, &desktop).map_err(|e| e.to_string())?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::STGM_READ;
    use windows::Win32::UI::Shell::SLGP_RAWPATH;

    fn account(id: &str, label: Option<&str>) -> Account {
        Account {
            id: id.to_string(),
            label: label.map(str::to_string),
            email: None,
            real_name: None,
            photo: None,
            profile_dir: (id != "main").then(|| id.to_string()),
            signed_in: None,
            color: None,
            last_opened: None,
        }
    }

    fn png(side: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bytes.extend(side.to_be_bytes());
        bytes.extend(side.to_be_bytes());
        bytes
    }

    #[test]
    fn a_photo_becomes_an_icon_with_the_same_picture() {
        let picture = png(256);
        let icon = photo_icon(&picture).unwrap();
        assert_eq!(
            &icon[..8],
            [0, 0, 1, 0, 1, 0, 0, 0],
            "one picture, 256 is written as 0"
        );
        assert_eq!(icon[14..18], (picture.len() as u32).to_le_bytes());
        assert_eq!(icon[18..22], 22u32.to_le_bytes());
        assert_eq!(icon[22..], picture);
        assert_eq!(
            photo_icon(&png(512)),
            None,
            "Windows does not read a bigger one"
        );
        assert_eq!(photo_icon(b"GIF89a, not a PNG at all"), None);
        assert_eq!(photo_icon(b""), None);
    }

    #[test]
    fn file_names_are_always_valid() {
        assert_eq!(file_stem("Claude", "Work"), "Claude Work");
        assert_eq!(file_stem("Claude", r"a/b\c:*?"), "Claude a-b-c---");
        assert_eq!(file_stem("Claude", ".. CON. "), "Claude CON");
        assert_eq!(file_stem("Claude", "..."), "Claude");
    }

    #[test]
    fn only_plain_ids_reach_a_command_line() {
        assert!(usable(&account("main", None)));
        assert!(usable(&account("work-2", Some("Work"))));
        assert!(
            !usable(&Account {
                profile_dir: None,
                ..account("a b", None)
            }),
            "the first card is no exception"
        );
        for bad in [r#"x" --user-data-dir=C:\"#, "a b", "--open", ""] {
            assert!(!usable(&account(bad, Some("Work"))), "{bad}");
        }
    }

    #[test]
    fn the_shortcut_opens_that_card_and_never_replaces_a_file() {
        let dir = std::env::temp_dir().join(format!("launcher-shortcut-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Claude Work.lnk"), "someone else's").unwrap();
        let folder = dir.clone();
        let (path, target, arguments) = with_com(move || {
            let exe = std::env::current_exe().unwrap();
            let path = save_shortcut(
                &exe,
                "Claude",
                &account("work", Some("Work")),
                &exe,
                &folder,
            )
            .map_err(|e| e.to_string())?;
            unsafe {
                let link: IShellLinkW =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                link.cast::<IPersistFile>()
                    .unwrap()
                    .Load(&HSTRING::from(path.as_path()), STGM_READ)
                    .unwrap();
                let (mut target, mut arguments) = ([0u16; 1024], [0u16; 1024]);
                link.GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
                    .unwrap();
                link.GetArguments(&mut arguments).unwrap();
                let text = |raw: &[u16]| {
                    String::from_utf16_lossy(raw)
                        .trim_end_matches('\0')
                        .to_string()
                };
                Ok((path, text(&target), text(&arguments)))
            }
        })
        .unwrap();
        assert_eq!(path, dir.join("Claude Work (2).lnk"));
        assert_eq!(PathBuf::from(target), std::env::current_exe().unwrap());
        assert_eq!(arguments, "--open work");
        assert_eq!(
            fs::read(dir.join("Claude Work.lnk")).unwrap(),
            b"someone else's"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_taskbar_list_ends_with_the_newest_cards_and_a_failure_is_tried_again() {
        let items = |name: &str| vec![("work".to_string(), name.to_string())];
        let list = JumpList::default();
        *lock(&list.wanted) = items("Work");
        list.bring_up_to_date(|_| Err("busy".to_string()));
        assert_ne!(*lock(&list.wanted), items("Work"), "wanted again next time");

        *lock(&list.wanted) = items("Office");
        list.bring_up_to_date(|written| {
            assert_eq!(*written, items("Office"));
            Ok(())
        });
        list.bring_up_to_date(|_| panic!("an older thread has nothing left to write"));
    }

    #[test]
    fn the_first_antigravity_account_is_in_the_list_only_next_to_another_one() {
        let mut cfg = store::default_config();
        cfg.accounts = vec![account("main", None)];
        cfg.antigravity = vec![account("antigravity-main", None)];
        let names = |cfg: &LauncherConfig| -> Vec<String> {
            jump_list_items(cfg).into_iter().map(|(_, n)| n).collect()
        };
        assert_eq!(names(&cfg), ["Main"]);
        cfg.antigravity.push(account("lab", Some("Lab")));
        assert_eq!(
            names(&cfg),
            ["Main", "Antigravity: Main", "Antigravity: Lab"]
        );
    }

    /// Windows keeps the list under an app id of this test, which is removed at the end.
    #[test]
    fn windows_accepts_the_taskbar_list() {
        with_com(|| {
            let app_id = "launcher.test.jumplist";
            let exe = std::env::current_exe().unwrap();
            let items = [
                ("main".to_string(), "Main".to_string()),
                ("work".to_string(), "Work 🚀".to_string()),
            ];
            let written = write_jump_list(app_id, &exe, &items);
            unsafe {
                let list: ICustomDestinationList =
                    CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER).unwrap();
                list.DeleteList(&HSTRING::from(app_id)).unwrap();
            }
            written.map_err(|e| e.to_string())
        })
        .unwrap();
    }
}
