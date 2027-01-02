//! What a right click offers where the page has no menu of its own: spelling, cutting and pasting, links from
//! elsewhere, and pictures. The web view's own menu is for a browser (back, reload, the page's source), so only
//! these of its entries are left.
use dioxus::desktop::DesktopContext;

/// Spelling is checked from here on too. `save` gets the address of a picture to put with the downloads.
pub fn attach(window: &DesktopContext, save: impl Fn(String) + Clone + 'static) {
    system::attach(window, save);
}

#[cfg(target_os = "linux")]
mod system {
    use std::{fs, io::Write, path::{Path, PathBuf}};

    use dioxus::desktop::{DesktopContext, wry::WebViewExtUnix};
    use gio::{SimpleAction, glib};
    use webkit2gtk::{ContextMenu, ContextMenuAction as Kind, ContextMenuExt, ContextMenuItem, ContextMenuItemExt, HitTestResultExt, SettingsExt, WebContextExt, WebViewExt};

    use crate::host;

    /// The languages of this computer, as dictionaries are called, and English, which many write here besides.
    fn languages() -> Vec<String> {
        let mut all: Vec<String> = glib::language_names().iter().map(|name| name.to_string()).filter(|name| name.len() > 1 && !name.contains(['.', '@'])).chain(["en_US".into()]).collect();
        let mut had = Vec::new();
        all.retain(|name| !had.contains(name) && { had.push(name.clone()); true });
        all
    }

    /// The word the cursor is in, and no line under it any more.
    const WORD: &str = r"(() => {
        const field = document.activeElement;
        if (!('selectionStart' in field)) return '';
        const [before, after] = [field.value.slice(0, field.selectionStart), field.value.slice(field.selectionStart)];
        field.spellcheck = false;
        setTimeout(() => (field.spellcheck = true), 100);
        return before.match(/[\p{L}\p{M}\p{N}'’]*$/u)[0] + after.match(/^[\p{L}\p{M}\p{N}'’]*/u)[0];
    })()";

    /// The web view's own entry for this stays grey here. Its spelling is enchant's, which reads the words that someone
    /// added from a file for each language, and again when that changes.
    fn learn(window: &DesktopContext) {
        let _ = window.webview.evaluate_script_with_callback(WORD, |word| {
            let folder = std::env::var_os("ENCHANT_CONFIG_DIR").map_or_else(|| glib::user_config_dir().join("enchant"), PathBuf::from);
            if let Some(word) = serde_json::from_str::<String>(&word).ok().filter(|word| is_word(word)) && let Err(error) = add(&folder, &languages(), &word) {
                eprintln!("a word couldn't be added to the dictionary: {error}");
            }
        });
    }

    pub fn is_word(word: &str) -> bool {
        !word.is_empty() && word.len() < 100 && !word.contains(char::is_whitespace) && !word.starts_with('#')
    }

    pub fn add(folder: &Path, languages: &[String], word: &str) -> std::io::Result<()> {
        let files: Vec<PathBuf> = languages.iter().map(|language| folder.join(format!("{language}.dic"))).collect();
        // There is one for each dictionary in use.
        let Some(file) = files.iter().find(|file| file.exists()).or(files.last()) else { return Ok(()) };
        fs::create_dir_all(folder)?;
        let there = fs::read_to_string(file).unwrap_or_default();
        let start = if there.is_empty() || there.ends_with('\n') { "" } else { "\n" };
        fs::OpenOptions::new().append(true).create(true).open(file)?.write_all(format!("{start}{word}\n").as_bytes())
    }

    /// An entry that does what we say. WebKit finds it by its name, so no two in a menu have the same.
    fn entry(label: &str, then: impl Fn() + 'static) -> ContextMenuItem {
        let action = SimpleAction::new(&label.to_lowercase().replace(' ', "-"), None);
        action.connect_activate(move |_, _| then());
        ContextMenuItem::from_gaction(&action, label, None)
    }

    pub fn attach(window: &DesktopContext, save: impl Fn(String) + Clone + 'static) {
        let view = window.webview.webview();
        if let Some(settings) = WebViewExt::settings(&view) {
            settings.set_enable_developer_extras(cfg!(debug_assertions));
        }
        if let Some(context) = view.context() {
            let languages = languages();
            context.set_spell_checking_languages(&languages.iter().map(String::as_str).collect::<Vec<_>>());
            context.set_spell_checking_enabled(true);
        }
        let window = window.clone();
        view.connect_context_menu(move |view, menu, _, hit| {
            let had = menu.items();
            let of = |kinds: &[Kind]| had.iter().filter(|item| !item.is_separator() && kinds.contains(&item.stock_action())).cloned().collect::<Vec<_>>();
            let mut sections = vec![of(&[Kind::SpellingGuess, Kind::NoGuessesFound])];
            sections[0].truncate(5);
            if !sections[0].is_empty() {
                let window = window.clone();
                sections[0].push(entry("Add to dictionary", move || learn(&window)));
            }
            if let Some(link) = hit.link_uri().filter(|link| ["http://", "https://", "mailto:"].iter().any(|start| link.starts_with(start))) {
                let (open, copied) = (link.to_string(), link.trim_start_matches("mailto:").to_owned());
                sections.push(vec![
                    entry("Open link in browser", move || host::leave_for(&open)),
                    entry(if link.starts_with("mailto:") { "Copy email address" } else { "Copy link" }, move || gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD).set_text(&copied)),
                ]);
            }
            if hit.context_is_image() {
                let mut picture = of(&[Kind::CopyImageToClipboard]);
                if let Some(address) = hit.image_uri() {
                    let save = save.clone();
                    picture.push(entry("Save image", move || save(address.to_string())));
                }
                sections.push(picture);
            }
            if hit.context_is_editable() {
                let command = |label: &str, command: &'static str| {
                    let view = view.clone();
                    entry(label, move || view.execute_editing_command(command))
                };
                sections.push(vec![command("Undo", "Undo"), command("Redo", "Redo")]);
                sections.push(of(&[Kind::Cut, Kind::Copy, Kind::Paste, Kind::PasteAsPlainText]));
                sections.push(of(&[Kind::SelectAll]));
            } else if hit.context_is_selection() {
                sections.push(of(&[Kind::Copy]));
            }
            sections.retain(|section| !section.is_empty());
            fill(menu, &sections);
            // Nothing to offer: no menu.
            sections.is_empty()
        });
    }

    fn fill(menu: &ContextMenu, sections: &[Vec<ContextMenuItem>]) {
        menu.remove_all();
        for (at, section) in sections.iter().enumerate() {
            if at > 0 {
                menu.append(&ContextMenuItem::new_separator());
            }
            section.iter().for_each(|item| menu.append(item));
        }
    }
}

#[cfg(windows)]
mod system {
    use dioxus::desktop::{DesktopContext, wry::WebViewExtWindows};
    use webview2_com::{ContextMenuRequestedEventHandler, Microsoft::Web::WebView2::Win32::{COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND, COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR, ICoreWebView2_11, ICoreWebView2ContextMenuItemCollection}, take_pwstr};
    use windows_core::{Interface, PWSTR};

    /// What is a browser's, by the names WebView2 has for them in every language.
    const NOT_OURS: [&str; 15] = ["back", "forward", "reload", "saveAs", "print", "share", "webCapture", "webSelect", "createQrCode", "inspectElement", "viewSource", "viewPageSource", "openLinkInNewWindow", "saveLinkAs", "magnifyImage"];

    /// It checks spelling by itself, in the languages of Windows, and asks where a picture goes.
    pub fn attach(window: &DesktopContext, _: impl Fn(String) + Clone + 'static) {
        let Ok(view) = window.webview.webview().cast::<ICoreWebView2_11>() else { return };
        let mut token = 0;
        let handler = ContextMenuRequestedEventHandler::create(Box::new(|_, asked| {
            // SAFETY: the menu is ours to change until this returns.
            asked.map_or(Ok(()), |asked| unsafe {
                // Nothing to offer: no menu.
                if tidy(&asked.MenuItems()?)? == 0 { asked.SetHandled(true) } else { Ok(()) }
            })
        }));
        // SAFETY: WebView2 keeps the handler for as long as the view is there.
        if let Err(error) = unsafe { view.add_ContextMenuRequested(&handler, &mut token) } {
            eprintln!("the menu on right click stays as it is: {error}");
        }
    }

    /// Answers how many are left.
    unsafe fn tidy(items: &ICoreWebView2ContextMenuItemCollection) -> windows_core::Result<u32> {
        // SAFETY: the caller's menu, on its own thread.
        unsafe {
            let mut count = 0;
            items.Count(&mut count)?;
            // Two lines in a row, or one at an end, are left where what was between them went.
            let mut line_after = true;
            for at in (0..count).rev() {
                let item = items.GetValueAtIndex(at)?;
                let mut kind = COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND::default();
                item.Kind(&mut kind)?;
                let line = kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR;
                let mut name = PWSTR::null();
                item.Name(&mut name)?;
                if (line && line_after) || NOT_OURS.contains(&take_pwstr(name).as_str()) {
                    items.RemoveValueAtIndex(at)?;
                } else {
                    line_after = line;
                }
            }
            items.Count(&mut count)?;
            if count > 0 {
                let mut kind = COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND::default();
                items.GetValueAtIndex(0)?.Kind(&mut kind)?;
                if kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR {
                    items.RemoveValueAtIndex(0)?;
                    count -= 1;
                }
            }
            Ok(count)
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod system {
    use dioxus::desktop::DesktopContext;

    pub fn attach(_: &DesktopContext, _: impl Fn(String) + Clone + 'static) {}
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::system::{add, is_word};

    #[test]
    fn words_go_to_the_dictionary_in_use() {
        let folder = std::env::temp_dir().join(format!("purrlor-words-{}", std::process::id()));
        let languages = ["de_DE".to_owned(), "en_US".to_owned()];
        add(&folder, &languages, "purrlor").expect("a folder for tests");
        std::fs::write(folder.join("de_DE.dic"), "katze").expect("a folder for tests");
        add(&folder, &languages, "mochi").expect("a folder for tests");
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).expect("a folder for tests");
        assert_eq!((read("en_US.dic").as_str(), read("de_DE.dic").as_str()), ("purrlor\n", "katze\nmochi\n"));
        std::fs::remove_dir_all(&folder).expect("a folder for tests");
        assert!(is_word("naïve") && !is_word("two words") && !is_word("") && !is_word("#note"));
    }
}
