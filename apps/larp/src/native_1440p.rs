//! Larp's native 1440p scene (`LARP_NATIVE_1440P`, `LARP_RENDER_1080P`)
//! for the supported Series X retail image (1.0.2.1).
//!
//! On Series X the title draws its scene at two thirds of its output each way
//! and its own temporal pass scales it up: at a 2560x1440 output that is a
//! 1707x960 scene, and distant detail is blurred. With the title's own
//! upscaler (no DLSS, FSR or DittoSR answering it), a 2560x1440 output and
//! Series X, the temporal pass's scene scale (one `f32` the title multiplies
//! the output by, `0x28F1E7E`) goes from 2/3 to 1: the scene is drawn at
//! 2560x1440. `LARP_RENDER_1080P=1` puts it at 1080 lines instead (3/4 of a
//! 1440-line output, at the output's shape), which the title scales up.
//! `LARP_NATIVE_1440P=0` leaves the stock two thirds.
//!
//! The rest of Larp's 1440p output is the base's already, so it is not
//! repeated here: the output size and the legacy UI fields (flag 1, the
//! 3840x2160 legacy size, so menus and HUD keep their size) are the F10
//! Resolution row's, written into the title's settings at its apply
//! (`larp_hle::settings`); the UI pool is grown for them
//! (`hooks::ui_pool_for_resolution`); the outputs of other shapes go through
//! the base's native output profile (`hooks::ultrawide_output`), which sets
//! this scale to 1 itself. Only `LARP_RENDER_1080P` changes it there.
//!
//! Ported from Larp's `native_1440p.rs` (GPL-3.0-or-later). The field is
//! compared with the stock value first, and the build by its hash: another
//! build is refused, not patched.

use anyhow::{Result, ensure};

/// The temporal pass's scene scale: a part of the output each way.
const TEMPORAL_SCALE: u32 = 0x028f_1e7e;
/// Its stock value.
const STOCK: f32 = 2.0 / 3.0;
/// Its value after the base's native output profile (`hooks::ultrawide_output`).
const PROFILE: f32 = 1.0;
/// The output Larp's native 1440p is for (the owner's target).
const OUTPUT_1440P: (u32, u32) = (2560, 1440);

/// What the start knows when the scene's size is chosen.
#[derive(Clone, Copy, Debug)]
struct Asked {
    series_x: bool,
    /// The title's output this run, if the layer sets it (F10 Resolution,
    /// `LARP_RESOLUTION`; with F1's aspect ratio on it).
    output: Option<(u32, u32)>,
    /// The output goes through the base's native output profile, which has
    /// set the scale to [`PROFILE`].
    profile: bool,
    /// DLSS, FSR or DittoSR answers the title's upscaler: its render size is
    /// the Upscaler mode row's, not this scale's.
    layer_upscaler: bool,
    /// `LARP_NATIVE_1440P`: `None` unset (on), else the switch's value.
    native: Option<bool>,
    /// `LARP_RENDER_1080P=1`.
    render_1080p: bool,
    /// `LARP_NATIVE_4K=1` (off unless set): every 16:9 output up to
    /// 3840x2160 is drawn at its own size with Upscaler off, not only
    /// 2560x1440.
    any_size: bool,
}

/// What is done: the scale changed from `from` to `to` (scene `scene`), and
/// the line said at the start.
#[derive(Clone, Debug, PartialEq)]
struct Plan {
    patch: Option<Patch>,
    line: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Patch {
    from: f32,
    to: f32,
    scene: (u32, u32),
}

/// The stock scene at `output`: two thirds each way, rounded up.
fn two_thirds((w, h): (u32, u32)) -> (u32, u32) {
    ((w * 2).div_ceil(3), (h * 2).div_ceil(3))
}

/// The scene of `LARP_RENDER_1080P`: 1080 lines at the output's shape (the
/// title scales both sides by one factor).
fn render_1080p_size(output: (u32, u32)) -> (u32, u32) {
    let width = (u64::from(output.0) * 1080 + u64::from(output.1) / 2) / u64::from(output.1.max(1));
    (width as u32, 1080)
}

fn plan(a: Asked) -> Plan {
    let say = |line: String| Plan {
        patch: None,
        line: Some(line),
    };
    let quiet = Plan {
        patch: None,
        line: None,
    };
    let asked_on = a.render_1080p || a.native == Some(true);
    // 16:9 up to 3840x2160, taken only when asked (`Asked::any_size`).
    let wide_16_9 = |(w, h): (u32, u32)| w <= 3840 && h <= 2160 && u64::from(w) * 9 == u64::from(h) * 16;
    let Some(output) = a.output.filter(|&o| o.1 == OUTPUT_1440P.1 || (a.any_size && wide_16_9(o))) else {
        return if asked_on {
            say("display        native 1440p left out: it needs a 1440-line output (F10 Resolution 2560x1440 or LARP_RESOLUTION=2560x1440)".to_owned())
        } else {
            quiet
        };
    };
    if !a.series_x {
        // A 1440-line scene stops the title at start on Series S (Larp's #313).
        return if asked_on {
            say("display        native 1440p left out on Series S: the title stops at start with a scene that large".to_owned())
        } else {
            quiet
        };
    }
    if a.layer_upscaler {
        return say(format!(
            "display        {}x{} output, scene sized by the layer's upscaler (F10 Upscaler mode); native 1440p only with Upscaler off",
            output.0, output.1
        ));
    }
    let from = if a.profile { PROFILE } else { STOCK };
    if a.render_1080p {
        let scene = render_1080p_size(output);
        return Plan {
            patch: Some(Patch {
                from,
                to: scene.1 as f32 / output.1 as f32,
                scene,
            }),
            line: Some(format!(
                "display        {}x{} SDR, scene {}x{} (LARP_RENDER_1080P), scaled up by the title's temporal pass",
                output.0, output.1, scene.0, scene.1
            )),
        };
    }
    if a.profile {
        // The base's native output profile draws the scene at the output's size already.
        return quiet;
    }
    if output != OUTPUT_1440P && !(a.any_size && wide_16_9(output)) {
        return quiet;
    }
    if a.native == Some(false) {
        let scene = two_thirds(output);
        return say(format!(
            "display        {}x{} SDR, scene {}x{} (LARP_NATIVE_1440P=0: the title's two thirds)",
            output.0, output.1, scene.0, scene.1
        ));
    }
    Plan {
        patch: Some(Patch {
            from,
            to: 1.0,
            scene: output,
        }),
        line: Some(format!(
            "display        {}x{} SDR, scene {}x{} (native 1440p, the title's own temporal pass at scale 1)",
            output.0, output.1, output.0, output.1
        )),
    }
}

/// The scale's new bytes, if `current` holds `from`'s.
fn rewritten(current: [u8; 4], from: f32, to: f32) -> Result<[u8; 4]> {
    ensure!(
        current == from.to_le_bytes(),
        "unexpected temporal scene scale {} (expected {from})",
        f32::from_le_bytes(current)
    );
    Ok(to.to_le_bytes())
}

/// The scene's size for this run, on the title mapped at `base` (the build
/// `hash`): after the resolution and the upscalers' prepare
/// (`larp_gpu::dlss::layer_upscaler_chosen`), before the title runs.
pub fn install(hash: &str, base: usize, series_x: bool) {
    let scale = scene_scale(hash, base, series_x);
    larp_core::TITLE_SCENE_NATIVE.store(scale == 1.0, std::sync::atomic::Ordering::Relaxed);
}

/// Sizes the scene ([`install`]) and returns the temporal pass's scale it is
/// left at.
fn scene_scale(hash: &str, base: usize, series_x: bool) -> f32 {
    let native = std::env::var_os("LARP_NATIVE_1440P")
        .map(|_| larp_core::switch::on("LARP_NATIVE_1440P"));
    let profile = larp_core::NATIVE_OUTPUT.get().copied();
    let plan = plan(Asked {
        series_x,
        output: profile.or_else(larp_hle::settings::requested_resolution),
        profile: profile.is_some(),
        layer_upscaler: larp_hle::dlss::layer_upscaler_chosen(),
        native,
        render_1080p: larp_core::switch::on("LARP_RENDER_1080P"),
        any_size: std::env::var_os("LARP_NATIVE_4K").is_some() && larp_core::switch::on("LARP_NATIVE_4K"),
    });
    // The scale as the title has it: the profile's 1, else the stock two thirds.
    let before = if profile.is_some() { PROFILE } else { STOCK };
    let Some(patch) = plan.patch else {
        if let Some(line) = plan.line {
            println!("{line}");
        }
        return before;
    };
    if hash != crate::hooks::RETAIL_BUILD {
        println!(
            "display        native 1440p left out: only known for the retail build {}",
            crate::hooks::RETAIL_BUILD
        );
        return before;
    }
    let at = base + TEMPORAL_SCALE as usize;
    // SAFETY: the mapped retail image (its hash, above); four bytes of its
    // data that only the temporal pass reads, and no title thread runs yet.
    let current = unsafe { (at as *const [u8; 4]).read_unaligned() };
    let done = rewritten(current, patch.from, patch.to).and_then(|new| {
        // SAFETY: as above; `patch` compares the bytes again before it writes.
        unsafe { larp_loader::patch(at, &current, &new) }.map_err(|e| anyhow::anyhow!("{e}"))
    });
    match done {
        Ok(()) => {
            if let Some(line) = plan.line {
                println!("{line}");
            }
            patch.to
        }
        Err(e) => {
            println!("display        native 1440p left out: {e:#}");
            before
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked() -> Asked {
        Asked {
            series_x: true,
            output: Some(OUTPUT_1440P),
            profile: false,
            layer_upscaler: false,
            native: None,
            render_1080p: false,
            any_size: false,
        }
    }

    #[test]
    fn the_default_draws_the_scene_at_a_2560x1440_output() {
        let p = plan(asked());
        assert_eq!(
            p.patch,
            Some(Patch {
                from: STOCK,
                to: 1.0,
                scene: (2560, 1440)
            })
        );
        assert!(p.line.unwrap().contains("scene 2560x1440"));
        // Explicitly on: the same.
        assert_eq!(
            plan(Asked {
                native: Some(true),
                ..asked()
            })
            .patch,
            p.patch
        );
    }

    #[test]
    fn off_keeps_the_titles_two_thirds() {
        let p = plan(Asked {
            native: Some(false),
            ..asked()
        });
        assert_eq!(p.patch, None);
        assert!(p.line.unwrap().contains("scene 1707x960"));
        assert_eq!(two_thirds((2560, 1440)), (1707, 960));
    }

    #[test]
    fn a_layer_upscaler_sizes_its_own_scene() {
        let p = plan(Asked {
            layer_upscaler: true,
            ..asked()
        });
        assert_eq!(p.patch, None);
        assert!(p.line.is_some());
        assert_eq!(
            plan(Asked {
                layer_upscaler: true,
                render_1080p: true,
                ..asked()
            })
            .patch,
            None
        );
    }

    #[test]
    fn other_outputs_and_series_s_are_left_alone() {
        for output in [
            None,
            Some((3840, 2160)),
            Some((1920, 1080)),
            Some((1280, 720)),
        ] {
            assert_eq!(
                plan(Asked { output, ..asked() }),
                Plan {
                    patch: None,
                    line: None
                },
                "{output:?}"
            );
            // Asked for by name: said, not patched.
            let p = plan(Asked {
                output,
                render_1080p: true,
                ..asked()
            });
            assert!(p.patch.is_none() && p.line.is_some());
        }
        assert_eq!(
            plan(Asked {
                series_x: false,
                ..asked()
            }),
            Plan {
                patch: None,
                line: None
            }
        );
        let p = plan(Asked {
            series_x: false,
            render_1080p: true,
            ..asked()
        });
        assert!(p.patch.is_none() && p.line.is_some());
    }

    #[test]
    fn render_1080p_is_three_quarters_at_any_shape() {
        let p = plan(Asked {
            render_1080p: true,
            ..asked()
        });
        assert_eq!(
            p.patch,
            Some(Patch {
                from: STOCK,
                to: 0.75,
                scene: (1920, 1080)
            })
        );
        // The base's native output profile has set the scale to 1 already.
        let p = plan(Asked {
            output: Some((3440, 1440)),
            profile: true,
            render_1080p: true,
            ..asked()
        });
        assert_eq!(
            p.patch,
            Some(Patch {
                from: PROFILE,
                to: 0.75,
                scene: (2580, 1080)
            })
        );
        // Without it the profile's full-size scene stays, unsaid.
        assert_eq!(
            plan(Asked {
                output: Some((3440, 1440)),
                profile: true,
                ..asked()
            }),
            Plan {
                patch: None,
                line: None
            }
        );
        assert_eq!(render_1080p_size((5120, 1440)), (3840, 1080));
        assert_eq!(render_1080p_size((2304, 1440)), (1728, 1080));
        assert_eq!(render_1080p_size((1920, 1440)), (1440, 1080));
        // A wide output not in the profile (it failed the run before this) is not ours.
        assert_eq!(
            plan(Asked {
                output: Some((3440, 1440)),
                ..asked()
            })
            .patch,
            None
        );
    }

    #[test]
    fn the_scale_is_written_only_over_the_expected_value() {
        let stock = STOCK.to_le_bytes();
        assert_eq!(rewritten(stock, STOCK, 1.0).unwrap(), 1.0f32.to_le_bytes());
        assert_eq!(
            rewritten(stock, STOCK, 0.75).unwrap(),
            0.75f32.to_le_bytes()
        );
        // Patched once (or another build): refused.
        assert!(rewritten(1.0f32.to_le_bytes(), STOCK, 1.0).is_err());
        assert!(rewritten([0; 4], STOCK, 1.0).is_err());
        assert!(rewritten(stock, PROFILE, 0.75).is_err());
        // The scale times the output is the scene.
        let p = plan(asked()).patch.unwrap();
        assert_eq!(((2560.0 * p.to) as u32, (1440.0 * p.to) as u32), p.scene);
    }

    /// With the retail executable named by `LARP_DISPLAY_PROFILE_TEST_IMAGE`
    /// (not part of the repository): the field holds the stock two thirds;
    /// without it, nothing is checked.
    #[test]
    fn the_retail_image_holds_the_stock_scale() {
        let Some(path) = std::env::var_os("LARP_DISPLAY_PROFILE_TEST_IMAGE") else {
            return;
        };
        let bytes = std::fs::read(path).unwrap();
        let image = larp_loader::prepare(&bytes).unwrap();
        assert_eq!(
            image.original_hash.to_hex().as_str(),
            crate::hooks::RETAIL_BUILD
        );
        let at = image.info.rva_to_file_offset(TEMPORAL_SCALE).unwrap() as usize;
        assert_eq!(image.bytes[at..at + 4], STOCK.to_le_bytes());
    }
}
