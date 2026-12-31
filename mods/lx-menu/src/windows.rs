use std::path::Path;

use pengvin_mod::{Host, NativeMod, declare_mod};
use vise_bridge::{ViseClient, ViseRegistration, resolve_subdir};

struct LxMenuMod(ViseClient);

impl NativeMod for LxMenuMod {
    fn init(host: Host) -> Result<Self, String> {
        let folder = resolve_subdir(host, "natives")
            .filter(|dir| Path::new(dir).join("lx_menu.asi").is_file())
            .ok_or("O arquivo do LX Menu está ausente. Reinstale o mod pelo launcher.")?;
        let registration = ViseRegistration {
            name: "LX Menu".into(),
            mod_dir: host.mod_dir().into(),
            init_fn: 0,
            shutdown_fn: 0,
            scripts_dir: None,
            vfs_dir: None,
            natives_dir: Some(folder),
        };
        Ok(Self(ViseClient::new(host, registration)))
    }

    fn register(&self, _host: Host) -> Result<(), String> {
        self.0.attach();
        Ok(())
    }

    fn shutdown(&self) {
        self.0.detach();
    }
}

declare_mod!(LxMenuMod);
