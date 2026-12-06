//! [`Selection`]: what the clipboard thread knows of the clipboard, kept apart from the
//! portal so its rules can be tested without one.

use std::path::PathBuf;

use jc_core::platform::ClipboardContent;

use super::mime;
use crate::x11::clipboard::files;

/// What JControl put on the clipboard: text or an image, or copied files (ADR-0020).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    Content(ClipboardContent),
    Files(Vec<PathBuf>),
}

/// What the clipboard holds, as far as this session knows.
#[derive(Debug, Default)]
pub struct Selection {
    /// What JControl put on the clipboard, while it still owns it.
    ours: Option<Held>,
    /// The types the clipboard's owner offers, once the portal has said.
    offers: Option<Vec<String>>,
}

/// How to answer a read of copied files.
#[derive(Debug, PartialEq, Eq)]
pub enum ReadFiles {
    /// JControl owns the clipboard: its own files, or `None` when it holds text or an image.
    Ours(Option<Vec<PathBuf>>),
    /// Read these file-list types from the owner, in turn, until one names files.
    Ask(Vec<String>),
    /// The owner offers no file list, or hasn't said what it offers.
    None,
}

/// How to answer a read.
#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    /// JControl owns the clipboard: its own content, without a round trip through the portal.
    Ours(ClipboardContent),
    /// Read these types from the owner, in order, until one decodes.
    Ask(Vec<String>),
}

impl Selection {
    /// The portal says the clipboard has a new owner offering `mimes`. Returns whether to
    /// report it as the user's copy: not when this session is the owner, since that is
    /// JControl's own write, so a peer's copy is never sent back to it.
    pub fn owner_changed(&mut self, session_is_owner: Option<bool>, mimes: &[String]) -> bool {
        self.offers = Some(mimes.to_vec());
        if session_is_owner == Some(true) {
            return false;
        }
        self.ours = None;
        true
    }

    /// JControl puts `content` on the clipboard. It is answered from here until another app
    /// takes the clipboard.
    pub fn wrote(&mut self, held: Held) {
        self.ours = Some(held);
    }

    /// The write failed: whatever JControl held before is no longer known to be there.
    pub fn write_failed(&mut self) {
        self.ours = None;
    }

    /// How to answer a read.
    pub fn read(&self) -> Read {
        match &self.ours {
            Some(Held::Content(content)) => Read::Ours(content.clone()),
            // Files are no text or image.
            Some(Held::Files(_)) => Read::Ask(Vec::new()),
            None => Read::Ask(mime::to_read(self.offers.as_deref())),
        }
    }

    /// How to answer a read of copied files: GNOME's list when the owner offers it, else
    /// its `text/uri-list`.
    pub fn read_files(&self) -> ReadFiles {
        match &self.ours {
            Some(Held::Files(paths)) => return ReadFiles::Ours(Some(paths.clone())),
            Some(Held::Content(_)) => return ReadFiles::Ours(None),
            None => {}
        }
        let Some(offers) = &self.offers else {
            return ReadFiles::None;
        };
        let asks = [files::GNOME_COPIED_FILES, files::URI_LIST]
            .iter()
            .filter_map(|wanted| {
                offers
                    .iter()
                    .find(|offer| offer.eq_ignore_ascii_case(wanted))
            })
            .cloned()
            .collect::<Vec<_>>();
        if asks.is_empty() {
            ReadFiles::None
        } else {
            ReadFiles::Ask(asks)
        }
    }

    /// The bytes to hand an app that pastes as `mime`, or `None` when JControl doesn't own the
    /// clipboard or doesn't offer that type.
    pub fn transfer(&self, mime: &str) -> Option<Vec<u8>> {
        match self.ours.as_ref()? {
            Held::Content(content) => mime::bytes_for(content, mime),
            Held::Files(paths) => files::bytes_for(paths, mime),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> ClipboardContent {
        ClipboardContent::Text(s.to_owned())
    }

    #[test]
    fn our_own_write_is_not_reported_back() {
        let mut selection = Selection::default();
        selection.wrote(Held::Content(text("from a peer")));
        assert!(!selection.owner_changed(Some(true), &[mime::TEXT[0].to_owned()]));
        assert_eq!(selection.read(), Read::Ours(text("from a peer")));
        assert_eq!(
            selection.transfer("text/plain"),
            Some(b"from a peer".to_vec())
        );
    }

    #[test]
    fn another_app_s_copy_is_reported_and_drops_ours() {
        let mut selection = Selection::default();
        selection.wrote(Held::Content(text("from a peer")));
        let offers = vec!["image/png".to_owned()];
        assert!(selection.owner_changed(Some(false), &offers));
        assert_eq!(selection.read(), Read::Ask(offers));
        assert_eq!(selection.transfer("text/plain"), None);
    }

    #[test]
    fn a_copy_with_no_owner_flag_counts_as_another_app_s() {
        let mut selection = Selection::default();
        assert!(selection.owner_changed(None, &[]));
        assert_eq!(selection.read(), Read::Ask(Vec::new()));
    }

    #[test]
    fn before_any_change_reads_try_text_then_png() {
        let selection = Selection::default();
        assert_eq!(
            selection.read(),
            Read::Ask(vec![mime::TEXT[0].to_owned(), mime::PNG.to_owned()])
        );
        assert_eq!(selection.transfer("text/plain"), None);
    }

    #[test]
    fn a_failed_write_forgets_what_we_held() {
        let mut selection = Selection::default();
        selection.wrote(Held::Content(text("a")));
        selection.write_failed();
        assert_eq!(selection.transfer("text/plain"), None);
        assert!(matches!(selection.read(), Read::Ask(_)));
    }

    #[test]
    fn our_files_are_answered_as_file_lists_and_are_no_text() {
        let mut selection = Selection::default();
        let paths = vec![PathBuf::from("/tmp/a b")];
        selection.wrote(Held::Files(paths.clone()));
        assert_eq!(selection.read_files(), ReadFiles::Ours(Some(paths.clone())));
        assert_eq!(selection.read(), Read::Ask(Vec::new()));
        assert_eq!(
            selection.transfer(files::URI_LIST),
            Some(files::uri_list(&paths))
        );
        assert_eq!(
            selection.transfer(files::GNOME_COPIED_FILES),
            Some(files::gnome_copied_files(&paths))
        );
        assert_eq!(selection.transfer("text/plain"), None);
    }

    #[test]
    fn another_app_s_files_are_read_as_gnome_s_list_first() {
        let mut selection = Selection::default();
        assert_eq!(selection.read_files(), ReadFiles::None, "offers unknown");
        let offers = vec![
            "text/plain".to_owned(),
            "text/uri-list".to_owned(),
            "x-special/gnome-copied-files".to_owned(),
        ];
        selection.owner_changed(Some(false), &offers);
        assert_eq!(
            selection.read_files(),
            ReadFiles::Ask(vec![
                "x-special/gnome-copied-files".to_owned(),
                "text/uri-list".to_owned()
            ])
        );
        selection.owner_changed(Some(false), &offers[..2]);
        assert_eq!(
            selection.read_files(),
            ReadFiles::Ask(vec!["text/uri-list".to_owned()])
        );
        selection.owner_changed(Some(false), &offers[..1]);
        assert_eq!(selection.read_files(), ReadFiles::None);
        selection.wrote(Held::Content(text("ours")));
        assert_eq!(selection.read_files(), ReadFiles::Ours(None));
    }

    #[test]
    fn a_type_we_did_not_offer_is_refused() {
        let mut selection = Selection::default();
        selection.wrote(Held::Content(text("a")));
        assert_eq!(selection.transfer("image/png"), None);
    }
}
