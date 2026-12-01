//! Profile: the account at the top left of the sidebar.

use super::*;

/// Set the name and the address of the account, as the sync and the load of
/// the send-as addresses do. An empty name is an account without a name.
struct Profile(&'static str, &'static str);

impl Act for Profile {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.me_name = self.0.to_string();
        fax.me = self.1.to_string();
        cx.notify();
    }
}

/// Show the invented photo of `demo::photo` as the photo of the account.
/// Demo mode starts without a photo, and a test build and a capture send no
/// request for it.
struct Photo;

impl Act for Photo {
    fn play(&self, fax: &mut Fax, _: &mut Window, cx: &mut Context<Fax>) {
        fax.photo = Some(Arc::new(demo::photo()));
        cx.notify();
    }
}

pub const SCENES: &[Scene] = &[
    Scene {
        name: "profile-long",
        about: "A long name and a long address of the account at the top left of the sidebar: both truncate",
        steps: &[Do(&Profile(
            "Alexandra Montgomery-Fitzgerald",
            "alexandra.montgomery-fitzgerald@sales.example.com",
        ))],
    },
    Scene {
        name: "profile-no-name",
        about: "An account without a name: only the address, on one line",
        steps: &[Do(&Profile("", demo::ME))],
    },
    Scene {
        name: "profile-photo",
        about: "The account with a photo: an invented image in a circle, in place of the initial",
        steps: &[Do(&Photo)],
    },
];
