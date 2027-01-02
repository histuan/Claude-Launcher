// Pre-UI user-facing texts shown in native Windows dialogs before the webview is ready, in English and Portuguese.
// Kept in one place. APP_NAME matches the window title in tauri.conf.json (the name from 1.1.0 on).
use std::path::Path;

pub use spoken::{portuguese, speak_portuguese};

#[cfg(not(test))]
mod spoken {
    use std::sync::atomic::{AtomicBool, Ordering};
    static PORTUGUESE: AtomicBool = AtomicBool::new(false);

    /// The language of the texts below: set at the start and when the person changes it.
    pub fn speak_portuguese(on: bool) {
        PORTUGUESE.store(on, Ordering::Relaxed);
    }

    pub fn portuguese() -> bool {
        PORTUGUESE.load(Ordering::Relaxed)
    }
}

/// One per thread: tests run side by side.
#[cfg(test)]
mod spoken {
    use std::cell::Cell;
    thread_local!(static PORTUGUESE: Cell<bool> = const { Cell::new(false) });

    pub fn speak_portuguese(on: bool) {
        PORTUGUESE.set(on);
    }

    pub fn portuguese() -> bool {
        PORTUGUESE.get()
    }
}

/// What the page is told, in its address and in the state.
pub fn page_language() -> &'static str {
    say("en", "pt")
}

fn say(english: &'static str, in_portuguese: &'static str) -> &'static str {
    if portuguese() {
        in_portuguese
    } else {
        english
    }
}

pub const APP_NAME: &str = "Multi-Account Launcher for AI";

/// Same as in src/renderer/strings.ts.
pub fn main_account() -> &'static str {
    say("Main", "Principal")
}

pub fn corrupt_config_title() -> &'static str {
    say(
        "Your cards could not be read",
        "Não foi possível ler seus cartões",
    )
}

pub const STARTUP_FAILED_TITLE: &str = APP_NAME;
pub const SELF_CHECK_TITLE: &str = APP_NAME;
const SELF_CHECK_NOTICE: &str = "A Claude update changed something";
const SELF_CHECK_DETAIL: &str = "Opening accounts still works. Some \"Not signed in\" labels may not show until the launcher is updated. Copy diagnostics (bottom-right) has the details.";

const SELF_CHECK_NOTICE_PT: &str = "Uma atualização do Claude mudou alguma coisa";
const SELF_CHECK_DETAIL_PT: &str = "Abrir contas continua funcionando. Alguns avisos de “Sem login” podem não aparecer até o launcher ser atualizado. Copiar diagnóstico (embaixo, à direita) traz os detalhes.";

pub fn self_check_body() -> String {
    if portuguese() {
        return format!("{SELF_CHECK_NOTICE_PT}\n\n{SELF_CHECK_DETAIL_PT}");
    }
    format!("{SELF_CHECK_NOTICE}\n\n{SELF_CHECK_DETAIL}")
}

pub fn corrupt_config_body(backup_path: &Path) -> String {
    if portuguese() {
        return format!(
            "O arquivo com a lista dos seus cartões estava danificado, então o launcher abriu sem eles. \
Suas contas estão seguras: cada uma continua na pasta dela.\n\n\
Uma cópia do arquivo danificado está em: {}",
            backup_path.display()
        );
    }
    format!(
        "The file that lists your cards was damaged, so the launcher started without them. \
Your accounts are safe: each one is still in its own folder.\n\n\
A copy of the damaged file is at: {}",
        backup_path.display()
    )
}

/// How to put each set-aside folder back by hand.
fn move_back(folders: &[(String, Option<String>)]) -> String {
    if portuguese() {
        let steps: Vec<String> = folders
            .iter()
            .map(|(folder, place)| match place {
                Some(place) => format!("Mova esta pasta:\n{folder}\npara:\n{place}"),
                None => format!("Mova esta pasta de volta para onde ela estava:\n{folder}"),
            })
            .collect();
        return format!(
            "Para restaurá-lo, feche o Claude primeiro. {}\n\nSe já houver uma pasta nesse lugar, renomeie essa outra em vez \
de apagá-la.",
            steps.join("\n\n")
        );
    }
    let steps: Vec<String> = folders
        .iter()
        .map(|(folder, place)| match place {
            Some(place) => format!("Move this folder:\n{folder}\nto:\n{place}"),
            None => format!("Move this folder back to where it was:\n{folder}"),
        })
        .collect();
    format!(
        "To restore it, close Claude first. {}\n\nIf there is already a folder in that place, rename that one instead of \
deleting it.",
        steps.join("\n\n")
    )
}

pub fn recovery_restore() -> &'static str {
    say("Restore main profile", "Restaurar perfil principal")
}

pub fn recovery_continue() -> &'static str {
    say("Continue sign-in", "Continuar o login")
}

/// Same words as `strings.recovery` in the interface. `can_continue` is true only when the Main
/// profile is proven to be set aside as a real folder; otherwise only Restore is offered.
pub fn sign_in_interrupted(card: &str, can_continue: bool) -> (&'static str, String) {
    if portuguese() {
        let tail = if can_continue {
            "Restaure agora, ou continue o login."
        } else {
            "Aperte OK para restaurá-lo agora."
        };
        return (
            "Um login foi interrompido",
            format!(
                "O launcher fechou durante o login de \u{201c}{card}\u{201d}. Seu perfil principal do Claude foi guardado \
à parte, não se perdeu. {tail}"
            ),
        );
    }
    let tail = if can_continue {
        "Restore it now, or continue the sign-in."
    } else {
        "Press OK to restore it now."
    };
    (
        "A sign-in was interrupted",
        format!(
            "The launcher closed while signing in to \u{201c}{card}\u{201d}. Your main Claude profile was set aside, \
not lost. {tail}"
        ),
    )
}

/// Same words as `strings.signIn.failed` in the interface. `unfinished`: the next start has something left to do.
pub fn sign_in_failed(set_aside: Option<&str>, unfinished: bool) -> (&'static str, String) {
    if portuguese() {
        let body = match set_aside {
            Some(path) => format!(
                "Seu perfil principal do Claude está seguro em:\n{path}\nAbra o launcher de novo para restaurá-lo."
            ),
            None if unfinished => "Seu perfil principal do Claude já voltou ao lugar. Abra o launcher de novo para terminar."
                .to_string(),
            None => "Seu perfil principal do Claude já voltou ao lugar. Tente de novo.".to_string(),
        };
        return (SIGN_IN_FAILED_PT, body);
    }
    let body = match set_aside {
        Some(path) => format!(
            "Your main Claude profile is safe in:\n{path}\nOpen the launcher again to restore it."
        ),
        None if unfinished => {
            "Your main Claude profile is back in place. Open the launcher again to finish."
                .to_string()
        }
        None => "Your main Claude profile is back in place. Try again.".to_string(),
    };
    ("Could not finish the sign-in", body)
}

const SIGN_IN_FAILED_PT: &str = "Não foi possível terminar o login";

pub fn card_folder_unreachable(card: &str, set_aside: Option<&str>) -> (&'static str, String) {
    if portuguese() {
        let main = match set_aside {
            Some(path) => format!("Seu perfil principal do Claude está seguro em:\n{path}"),
            None => "Seu perfil principal do Claude está no lugar dele.".to_string(),
        };
        return (
            SIGN_IN_FAILED_PT,
            format!(
                "O launcher não consegue acessar a pasta da conta que estava no login:\n{card}\n\nSe ela fica em uma unidade \
desconectada, conecte a unidade e abra o launcher de novo. Nada foi alterado.\n\n{main}\n\nAté lá, não dá para abrir sua \
conta principal pelo launcher."
            ),
        );
    }
    let main = match set_aside {
        Some(path) => format!("Your main Claude profile is safe in:\n{path}"),
        None => "Your main Claude profile is in its place.".to_string(),
    };
    (
        "Could not finish the sign-in",
        format!(
            "The launcher cannot reach the folder of the account being signed in:\n{card}\n\nIf it is on a drive that is \
disconnected, connect the drive and open the launcher again. Nothing was changed.\n\n{main}\n\nUntil then, your main \
account cannot be opened from the launcher."
        ),
    )
}

pub fn main_profile_not_found(slot: &str, set_aside: &str) -> (&'static str, String) {
    if portuguese() {
        return (
            "Seu perfil principal do Claude não foi encontrado",
            format!(
                "Um login foi interrompido, e seu perfil principal do Claude não está em nenhuma destas pastas:\n{slot}\n\
{set_aside}\n\nSe você o mudou de lugar, coloque-o de volta na primeira e abra o launcher de novo. Nada foi alterado."
            ),
        );
    }
    (
        "Your main Claude profile was not found",
        format!(
            "A sign-in was interrupted, and your main Claude profile is in neither of these folders:\n{slot}\n\
{set_aside}\n\nIf you moved it, put it back in the first one and open the launcher again. Nothing was changed."
        ),
    )
}

pub fn set_aside_without_marker(folders: &[(String, Option<String>)]) -> (&'static str, String) {
    if portuguese() {
        return (
            "Seu perfil principal do Claude foi guardado à parte",
            format!(
                "Um login não terminou, e o launcher não tem registro dele. Nada foi alterado, e seu perfil principal do \
Claude está seguro.\n\n{}\n\nAté lá, não dá para abrir sua conta principal pelo launcher.",
                move_back(folders)
            ),
        );
    }
    (
        "Your main Claude profile was set aside",
        format!(
            "A sign-in did not finish, and the launcher has no record of it. Nothing was changed, and your main Claude \
profile is safe.\n\n{}\n\nUntil then, your main account cannot be opened from the launcher.",
            move_back(folders)
        ),
    )
}

pub fn set_aside_unknown(reason: &str) -> (&'static str, String) {
    if portuguese() {
        return (
            "Não foi possível conferir seu perfil principal do Claude",
            format!(
                "O launcher não conseguiu conferir se um login interrompido deixou seu perfil principal do Claude guardado à \
parte:\n{reason}\n\nNada foi alterado. Não dá para abrir sua conta principal pelo launcher até isso ser resolvido."
            ),
        );
    }
    (
        "Could not check your main Claude profile",
        format!(
            "The launcher could not check whether an unfinished sign-in left your main Claude profile set aside:\n{reason}\n\n\
Nothing was changed. Your main account cannot be opened from the launcher until this is solved."
        ),
    )
}

/// `folders`: None when the launcher could not look for them.
pub fn unreadable_marker(
    marker: &Path,
    folders: Option<&[(String, Option<String>)]>,
) -> (&'static str, String) {
    if portuguese() {
        let place = match folders {
            None => {
                "Não deu para conferir se seu perfil principal do Claude está guardado à parte."
                    .to_string()
            }
            Some([]) => {
                "Seu perfil principal do Claude não foi encontrado guardado à parte.".to_string()
            }
            Some(folders) => format!(
                "Seu perfil principal do Claude foi guardado à parte. {}",
                move_back(folders)
            ),
        };
        return (
            "Um login não terminou",
            format!(
                "O launcher não conseguiu ler o registro de um login. Nada foi alterado.\n\n{place}\n\nQuando seu perfil \
principal do Claude estiver no lugar dele, apague este registro e abra o launcher de novo:\n{}\n\nAté lá, não dá para \
abrir sua conta principal pelo launcher.",
                marker.display()
            ),
        );
    }
    let place = match folders {
        None => "It could not check whether your main Claude profile is set aside.".to_string(),
        Some([]) => "Your main Claude profile was not found set aside.".to_string(),
        Some(folders) => format!(
            "Your main Claude profile was set aside. {}",
            move_back(folders)
        ),
    };
    (
        "A sign-in did not finish",
        format!(
            "The launcher could not read its record of a sign-in. Nothing was changed.\n\n{place}\n\nWhen your main Claude \
profile is in its place, delete this record and open the launcher again:\n{}\n\nUntil then, your main account cannot \
be opened from the launcher.",
            marker.display()
        ),
    )
}

pub fn startup_failed_body(reason: &str) -> String {
    if portuguese() {
        return format!("Não foi possível iniciar o launcher.\n\n{reason}");
    }
    format!("Could not start the launcher.\n\n{reason}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn corrupt_config_notice_keeps_reassurance_and_backup_path() {
        let backup = PathBuf::from(
            r"C:\Users\JohnDoe\AppData\Roaming\claude-launcher-tauri-dev\config.json.corrupt-123",
        );
        let body = corrupt_config_body(&backup);
        assert!(body.contains("The file that lists your cards was damaged"));
        assert!(body.contains("Your accounts are safe: each one is still in its own folder."));
        assert!(body.contains(&format!(
            "A copy of the damaged file is at: {}",
            backup.display()
        )));
    }

    #[test]
    fn startup_failed_notice_includes_reason() {
        let body = startup_failed_body("Environment variable APPDATA is missing or empty");
        assert!(body.starts_with("Could not start the launcher."));
        assert!(body.contains("APPDATA"));
    }

    #[test]
    fn self_check_notice_matches_strings_self_check() {
        let body = self_check_body();
        assert!(body.contains("A Claude update changed something"));
        assert!(body.contains(
            "Opening accounts still works. Some \"Not signed in\" labels may not show until the launcher is updated. Copy diagnostics (bottom-right) has the details."
        ));
    }

    /// Every text in both languages: different words, the same folders and files in them.
    #[test]
    fn the_portuguese_texts_name_the_same_places() {
        let folders = [
            ("C:\\aside-1".to_string(), Some("C:\\place-1".to_string())),
            ("C:\\aside-2".to_string(), None),
        ];
        let marker = Path::new("C:\\marker");
        let all = || {
            vec![
                (main_account(), String::new()),
                (corrupt_config_title(), corrupt_config_body(marker)),
                (recovery_restore(), self_check_body()),
                (recovery_continue(), startup_failed_body("C:\\reason")),
                sign_in_interrupted("C:\\card", true),
                sign_in_interrupted("C:\\card", false),
                sign_in_failed(Some("C:\\aside-1"), false),
                sign_in_failed(None, true),
                sign_in_failed(None, false),
                card_folder_unreachable("C:\\card", Some("C:\\aside-1")),
                card_folder_unreachable("C:\\card", None),
                main_profile_not_found("C:\\slot", "C:\\aside-1"),
                set_aside_without_marker(&folders),
                set_aside_unknown("C:\\reason"),
                unreadable_marker(marker, None),
                unreadable_marker(marker, Some(&[])),
                unreadable_marker(marker, Some(&folders)),
            ]
        };
        let places = |text: &str| -> Vec<String> {
            let mut found: Vec<String> = text
                .split("C:\\")
                .skip(1)
                .map(|rest| {
                    rest.chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                        .collect()
                })
                .collect();
            found.sort();
            found
        };
        let english = all();
        speak_portuguese(true);
        let portuguese = all();
        speak_portuguese(false);
        for (en, pt) in english.iter().zip(&portuguese) {
            assert_ne!(en.0, pt.0);
            assert!(en.1.is_empty() || en.1 != pt.1, "{}", en.1);
            assert_eq!(places(&en.1), places(&pt.1), "{}", pt.1);
        }
    }

    #[test]
    fn text_does_not_depend_on_other_modules() {
        let code = include_str!("text.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap_or("");
        assert!(!code.contains("crate::"));
    }
}
