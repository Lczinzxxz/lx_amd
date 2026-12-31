use super::*;

impl Takeover {
    pub fn step(
        &mut self,
        now: u64,
        player_ped: usize,
        s: Option<&StandIn>,
        fit: &mut dyn FnMut(u8, u32) -> FitAnswer,
        game: &mut dyn Game,
        dress: &mut dyn DressLink,
        log: &mut dyn FnMut(&str, &[(&str, String)]),
    ) {
        if self.stopped() || self.items.is_empty() {
            return;
        }
        let Some(s) = s else {
            self.stash();
            if let Some((ped, _)) = self.target.take() {
                log("takeover_lost", &[("ped", format!("0x{ped:x}"))]);
                self.phase = TPhase::Idle;
                self.not_ready = 0;
                // an unanswered look belongs to that copy; the next one starts from its base look again
                self.coll_job = None;
                self.coll_applied = None;
                self.coll_check = None;
                self.coll_pairs = None;
                self.single_swap.clear();
            }
            return;
        };
        if s.ped == 0 || s.ped == player_ped {
            return self.stop("target_is_player", log);
        }
        let who = (s.ped, s.ent);
        if let Some(since) = self.rebase_wait {
            let since = since.unwrap_or(now);
            self.rebase_wait = Some(Some(since));
            // nothing left to dress (a pick of what is worn, a close with nothing tried) goes on at once
            let done = !(self.installed_fn)() || !(self.pending_fn)() || now.saturating_sub(since) >= REBASE_TIMEOUT_MS;
            if !done {
                // pswap is still dressing the player: the copy is left to its dress (no repair, no old base)
                return;
            }
            self.rebase_wait = None;
            let k = self.look_key;
            self.rebase_start = None;
            self.book.clear();
            self.target = None;
            self.target_key = 0; // nothing of the old character's look is stashed
            self.session_of = None;
            self.worn_by_us = None;
            self.preview_off = None;
            self.coll_applied = None;
            self.coll_dressed = false;
            self.coll_pairs = None;
            log("takeover_rebase", &[("key", format!("0x{k:x}")), ("base", s.base.as_ref().or(s.worn.as_ref()).map_or(0, |b| b.len()).to_string())]);
        }
        if self.target != Some(who) {
            self.stash();
            let id = self.session_identity(who);
            if self.session_of.is_some_and(|prev| prev != id) {
                self.drop_character_pick();
            }
            self.session_of = Some(id);
            log("takeover_target", &[("ped", format!("0x{:x}", s.ped)), ("ent", s.ent.to_string()), ("mtype", s.mtype.to_string()), ("worn", s.worn.as_ref().map_or("unreadable".into(), |w| w.len().to_string()))]);
            self.target = Some(who);
            self.phase = TPhase::Idle;
            self.not_ready = 0;
            if self.worn_by_us.is_some_and(|(_, on)| on != who) {
                self.worn_by_us = None; // another copy: ours went with the old one
            }
            self.coll_job = None;
            self.coll_applied = None;
            self.coll_check = None;
            self.coll_pairs = None;
            self.single_off = None;
            self.single_swap.clear();
            self.coll_dressed = false;
            self.prefetched = None;
            self.coll_base_fails = 0;
            self.coll = match self.coll_off.clone().map_or_else(|| dress.ready(s.ped), Err) {
                Ok(()) => true,
                Err(why) => {
                    log("takeover_mode", &[("mode", "per_piece".into()), ("why", clean(&why))]);
                    false
                }
            };
            if self.coll {
                log("takeover_mode", &[("mode", "collection".into())]);
                self.worn_by_us = None; // every look replaces the whole outfit: nothing is taken off piece by piece
            }
            let mut restored = false;
            // a copy that already wears ours (it came back) keeps the baseline it had
            if self.worn_by_us.is_none() {
                self.baseline = s.base.clone().or_else(|| s.worn.clone()).unwrap_or_default();
                self.own_worn = s.worn.clone().unwrap_or_default();
                self.hair_seen.clear();
                self.start = self.baseline.clone();
                self.restore_failed.clear();
                self.restore_tries.clear();
                self.restore_refused.clear();
                self.restore_loading.clear();
                self.dressing = if !self.coll && self.baseline != self.own_worn { DRESS_TICKS } else { 0 };
                self.shed.clear();
                if self.dressing > 0 {
                    log("takeover_dressing", &[("base", self.baseline.len().to_string()), ("own", self.own_worn.len().to_string()), ("mode", "per_piece".into())]);
                }
                self.ours.clear();
                self.undo.clear();
                self.redo.clear();
                self.base_vars.clear();
                self.pending_keep = None;
                // this character's page from earlier in the session (Jason / Lucia edit swap): its look comes back
                if let Some(pg) = (self.look_key != 0).then(|| self.look_page(self.look_key).cloned()).flatten() {
                    restored = true;
                    self.baseline = pg.baseline;
                    self.start = pg.start;
                    self.undo = pg.undo;
                    self.redo = pg.redo;
                    self.base_vars = pg.base_vars;
                    self.displaced = pg.displaced;
                    self.dressing = if !self.coll && self.baseline != self.own_worn { DRESS_TICKS } else { 0 };
                    log("takeover_book_restored", &[("key", format!("0x{:x}", self.look_key)), ("base", self.baseline.len().to_string()), ("undo", self.undo.len().to_string())]);
                }
                // the same character taken again after a rebase: Reset keeps going back to the menu-open outfit
                if let Some(st) = kept_start(self.rebase_start.as_ref(), self.look_key, restored) {
                    log("takeover_start_kept", &[("key", format!("0x{:x}", self.look_key)), ("start", st.len().to_string()), ("base", self.baseline.len().to_string())]);
                    self.start = st;
                }
            }
            // consumed by the first stand-in after the rebase, whichever character it is (never kept for a later one)
            self.rebase_start = None;
            self.target_key = self.look_key;
            // the parlor copy (Mandy) stands in only with the lead's book page in hand and whole-outfit dressing on
            self.parlor_target = self.parlor.as_ref().is_some_and(|p| (p.ped, p.ent) == who);
            if self.parlor_target {
                let why = if !self.coll {
                    Some("no whole-outfit dressing for the parlor copy")
                } else if !restored {
                    Some("no look book page for the edited lead")
                } else {
                    None
                };
                match why {
                    Some(w) => {
                        self.parlor_refused = Some(w.into());
                        log("parlor_refused", &[("why", clean(w))]);
                    }
                    None => {
                        let own = self.parlor.as_ref().map_or(0, |p| p.base.len());
                        log("parlor_target", &[("ped", format!("0x{:x}", s.ped)), ("own", own.to_string()), ("lead_base", self.baseline.len().to_string()), ("key", format!("0x{:x}", self.look_key))]);
                    }
                }
            }
        }
        // a keep that was asked before its item was on the copy: kept the moment it is (any phase)
        if let (Some((k, combine)), Some(w)) = (self.pending_keep, s.worn.as_ref()) {
            if pick_on_copy(&self.phase, k, w) {
                let w = w.clone();
                return self.keep(k, combine, &w, log);
            }
        }
        // the parlor copy refused (no book page, no whole-outfit dressing): nothing is put on it; the DLL takes the
        // Lucia copy back next tick
        if self.parlor_target && self.parlor_refused.is_some() {
            return;
        }
        // whole-outfit dressing back after a stall: the copy's script runs again; the base goes on whole first
        if !self.coll && self.coll_stalled && self.coll_off.is_none() && dress.alive() && dress.ready(s.ped).is_ok() {
            self.coll_stalled = false;
            self.coll = true;
            self.coll_dressed = false;
            self.coll_job = None;
            self.coll_applied = None;
            self.coll_check = None;
            self.coll_pairs = None;
            self.single_swap.clear();
            self.worn_by_us = None;
            self.restore_tries.clear();
            self.restore_failed.clear();
            self.phase = TPhase::Idle;
            log("takeover_coll_resumed", &[("base", self.baseline.len().to_string())]);
        }
        if self.coll {
            return self.step_coll(now, s, who, fit, game, dress, log);
        }
        // a whole outfit is one collection: piece by piece it is not shown (whole-outfit dressing is off for this copy)
        if let Some(o) = self.pinned.filter(|i| cac_core::outfits::is_outfit(*i)) {
            log("outfit_skip", &[("outfit", format!("{o:08x}")), ("why", "needs_collection_dressing".into())]);
            self.pinned = None;
            self.pending_keep = None;
            if matches!(self.phase, TPhase::Requesting { item, .. } | TPhase::Showing { item, .. } if item == o) {
                self.phase = TPhase::Idle;
            }
        }
        let n = self.items.len();
        match self.phase.clone() {
            TPhase::Stopped(_) => {}
            TPhase::Idle => {
                // per-piece fallback mode (`self.coll == false`): never call `coll_post` here.
                // our previous item comes off first (also before any stop below)
                let mut just_off = None;
                if let Some((prev, _)) = self.worn_by_us {
                    match game.unequip(prev) {
                        Ok(()) => {
                            log("takeover_off", &[("item", format!("{prev:08x}"))]);
                            self.worn_by_us = None;
                            self.not_ready = 0;
                            just_off = Some(prev);
                        }
                        Err(GameError::Fault(_)) => return self.stop("fault", log),
                        Err(GameError::NotReady) if self.not_ready < TAKEOVER_NOT_READY_RETRIES => {
                            self.not_ready += 1;
                            return;
                        }
                        Err(e) => {
                            log("takeover_off_failed", &[("item", format!("{prev:08x}")), ("why", format!("{e:?}"))]);
                            self.worn_by_us = None;
                            self.not_ready = 0;
                        }
                    }
                }
                // anything of the copy's own outfit that one of ours evicted goes back on first
                if self.worn_by_us.is_none() {
                    if let Some(w) = s.worn.as_ref() {
                        // ours that the base no longer holds (an undo, a replaced keep) come off
                        let extra: Vec<u32> = w.iter().copied().filter(|i| self.ours.contains(i) && !self.baseline.contains(i) && Some(*i) != just_off).collect();
                        let mut acted = false;
                        for x in extra {
                            match game.unequip(x) {
                                Ok(()) => {
                                    log("takeover_off", &[("item", format!("{x:08x}"))]);
                                    acted = true;
                                }
                                Err(GameError::Fault(_)) => return self.stop("fault", log),
                                Err(e) => log("takeover_off_failed", &[("item", format!("{x:08x}")), ("why", format!("{e:?}"))]),
                            }
                        }
                        // a restore that landed starts its count again: the next preview in the same slot pushing it off
                        // again is not a conflict (run 07: kept pieces were given up after two previews)
                        // (live r18e 07:20: a fur suit and her own pieces in the same slots put back in turn every 0.5 s:
                        // a count cleared on landing never reached the limit) counts hold until the next preview
                        let mut missing: Vec<u32> = self.baseline.iter().copied().filter(|b| !w.contains(b) && !self.restore_failed.contains(b)).collect();
                        // two base items the game will not wear together: each is put on once per preview, then given up
                        // (logged `takeover_restore_conflict`; owner 12-11: a fur suit flickered against her own pieces)
                        missing.retain(|m| {
                            let n = self.restore_tries.iter().find(|(i, _)| i == m).map_or(0, |(_, n)| *n);
                            if n >= RESTORE_TRIES_PER_PREVIEW {
                                log("takeover_restore_conflict", &[("item", format!("{m:08x}"))]);
                                self.restore_failed.push(*m);
                                return false;
                            }
                            true
                        });
                        if acted && missing.is_empty() {
                            return; // the next tick reads the list after the removals
                        }
                        let outstanding = !missing.is_empty();
                        if !missing.is_empty() {
                            // run 09 (12-10): the player's pieces put straight on the preview copy were all refused
                            // (DirectEquipItem returned 0, 24 of 24): the copy's asset is asked for first, as for a
                            // preview, and put on once resident. A piece still loading never holds up the previews.
                            let mut equipped_any = false;
                            for m in missing.into_iter().take(RESTORE_PER_TICK) {
                                match game.resident(piece(m)) {
                                    Ok(true) => {}
                                    Ok(false) => {
                                        match game.request(piece(m)) {
                                            Err(GameError::Fault(_)) => return self.stop("fault", log),
                                            _ => {}
                                        }
                                        let n = self.restore_loading.iter_mut().find(|(i, _)| *i == m).map(|(_, n)| {
                                            *n += 1;
                                            *n
                                        });
                                        let n = n.unwrap_or_else(|| {
                                            self.restore_loading.push((m, 1));
                                            1
                                        });
                                        if n >= RESTORE_LOAD_TICKS {
                                            log("takeover_restore_failed", &[("item", format!("{m:08x}")), ("why", "not_resident".into()), ("asks", n.to_string())]);
                                            self.restore_failed.push(m);
                                        }
                                        continue;
                                    }
                                    Err(GameError::Fault(_)) => return self.stop("fault", log),
                                    Err(_) => {}
                                }
                                match game.equip(piece(m)) {
                                    Ok(()) => {
                                        equipped_any = true; // only a piece that went on holds up the previews a tick
                                        log("takeover_restore", &[("item", format!("{m:08x}"))]);
                                        match self.restore_tries.iter_mut().find(|(i, _)| *i == m) {
                                            Some((_, n)) => *n += 1,
                                            None => self.restore_tries.push((m, 1)),
                                        }
                                        self.restore_refused.retain(|(i, _)| *i != m);
                                    }
                                    Err(GameError::Fault(_)) => return self.stop("fault", log),
                                    Err(e) => {
                                        let n = match self.restore_refused.iter_mut().find(|(i, _)| *i == m) {
                                            Some((_, n)) => {
                                                *n += 1;
                                                *n
                                            }
                                            None => {
                                                self.restore_refused.push((m, 1));
                                                1
                                            }
                                        };
                                        if n >= RESTORE_REFUSALS {
                                            log("takeover_restore_failed", &[("item", format!("{m:08x}")), ("why", format!("{e:?}")), ("asks", n.to_string())]);
                                            self.restore_failed.push(m);
                                        }
                                    }
                                }
                            }
                            // most of the asked base refused: the stand-in's own clothes become its base, so a
                            // try-on taken off gives back what was under it instead of a bare slot
                            if self.restore_failed.len() * 2 > self.baseline.len() && !self.own_worn.is_empty() && self.baseline != self.own_worn {
                                log("takeover_base_own", &[("refused", self.restore_failed.len().to_string()), ("own", self.own_worn.len().to_string())]);
                                self.baseline = self.own_worn.clone();
                                self.start = self.baseline.clone();
                                self.restore_failed.clear();
                                self.restore_tries.clear();
                self.restore_refused.clear();
                self.restore_loading.clear();
                            }
                            if equipped_any {
                                if self.dressing > 0 {
                                    self.dressing -= 1;
                                }
                                return; // the next tick reads the restored list
                            }
                        }
                        // a new copy: the player's outfit goes on before any preview (pieces still loading are waited
                        // for, up to DRESS_TICKS), then the copy's own pieces the player does not wear come off, once each
                        if self.dressing > 0 {
                            self.dressing -= 1;
                            if outstanding && self.dressing > 0 {
                                return;
                            }
                            if self.baseline != self.own_worn {
                                let own: Vec<u32> = w.iter().copied().filter(|i| !self.baseline.contains(i) && !self.ours.contains(i) && !self.shed.contains(i)).collect();
                                for x in own {
                                    self.shed.push(x);
                                    match game.unequip(x) {
                                        Ok(()) => log("takeover_shed", &[("item", format!("{x:08x}"))]),
                                        Err(GameError::Fault(_)) => return self.stop("fault", log),
                                        Err(e) => log("takeover_shed_failed", &[("item", format!("{x:08x}")), ("why", format!("{e:?}"))]),
                                    }
                                }
                            }
                            log("takeover_dressed", &[("missing", if outstanding { "some" } else { "none" }.into()), ("failed", self.restore_failed.len().to_string()), ("shed", self.shed.len().to_string())]);
                            self.dressing = 0;
                            return; // the next tick reads the dressed list
                        }
                    }
                }
                if let Some(item) = self.pinned {
                    let mut item = hair_rig(fur_rig(item, log), log);
                    let fit_id = cac_core::addon::fit_anchor(item);
                    let bypass_fit = self.known_cat(item).is_some_and(|c| {
                        matches!(
                            c.as_str(),
                            "Lipstick" | "Eyeshadow" | "Eyeliner" | "Blush" | "Brows" | "Lashes" | "Makeup" | "Fingernails" | "Toenails" | "Nails" | "Grills"
                        )
                    });
                    match if bypass_fit { Ok(None) } else { fit(s.mtype, fit_id) } {
                        Err(()) => return self.stop("fault", log),
                        Ok(Some(false)) => match fur_misfit(item, s.mtype, fit, log) {
                            Some(use_item) => item = use_item,
                            None => {
                                // a pick that does not fit this body: said once, then nothing until the next pick
                                log("takeover_misfit", &[("item", format!("{item:08x}")), ("mtype", s.mtype.to_string())]);
                                note_wear_refused(item);
                                self.pinned = None;
                                return;
                            }
                        },
                        Ok(_) => {}
                    }
                    match game.request(piece(item)) {
                        Ok(()) => {
                            self.not_ready = 0;
                            self.phase = TPhase::Requesting { item, since: now };
                            self.restore_tries.clear(); // a new preview: the base's put-back counts start again
                        }
                        Err(e) => self.failed(item, "request", e, log),
                    }
                    return;
                }
                if self.pick_seq != 0 {
                    return; // the menu is in charge: no list cycling once it has picked
                }
                if self.idx >= n {
                    return; // one round of the list, then the copy is left as it is
                }
                let mut chosen = None;
                for _ in 0..n {
                    if self.idx >= n {
                        return;
                    }
                    let it = self.items[self.idx % n];
                    match fit(s.mtype, it) {
                        Err(()) => return self.stop("fault", log),
                        Ok(Some(false)) => self.idx += 1,
                        Ok(_) => {
                            chosen = Some(it);
                            break;
                        }
                    }
                }
                let Some(item) = chosen else { return self.stop("no_item_fits", log) };
                match game.request(piece(item)) {
                    Ok(()) => {
                        self.not_ready = 0;
                        self.phase = TPhase::Requesting { item, since: now };
                        self.restore_tries.clear(); // a new preview: the base's put-back counts start again
                    }
                    Err(e) => self.failed(item, "request", e, log),
                }
            }
            TPhase::Requesting { item, since } => match game.resident(piece(item)) {
                Ok(true) => match game.equip(piece(item)) {
                    Ok(()) => {
                        self.worn_by_us = Some((item, who));
                        if !self.ours.contains(&item) {
                            self.ours.push(item);
                        }
                        self.not_ready = 0;
                        self.phase = TPhase::Showing { item, since: now, equipped: now, reequips: 0 };
                        log("takeover_shown", &[("item", format!("{item:08x}")), ("ped", format!("0x{:x}", s.ped)), ("wait_ms", now.saturating_sub(since).to_string())]);
                    }
                    Err(e) => self.failed(item, "equip", e, log),
                },
                Ok(false) if now.saturating_sub(since) > self.resident_ms => self.failed(item, "resident", GameError::Refused("timeout"), log),
                Ok(false) => {}
                Err(e) => self.failed(item, "resident", e, log),
            },
            TPhase::Showing { item, since, equipped, reequips } => {
                if self.pinned.is_none() && now.saturating_sub(since) >= self.cycle_ms {
                    self.idx += 1;
                    self.phase = TPhase::Idle;
                    return;
                }
                if let (Some((k, combine)), Some(w)) = (self.pending_keep, s.worn.as_ref()) {
                    if k == item && w.contains(&item) {
                        let w = w.clone();
                        return self.keep(item, combine, &w, log);
                    }
                }
                let gone = s.worn.as_ref().is_some_and(|w| !w.contains(&item));
                if self.colour_due(item, gone, now.saturating_sub(equipped)) {
                    // the piece-by-piece path misses the colour composite far more often (DK s0): one more equip
                    self.colour_redone = Some((item, self.preview_no));
                    match game.equip(piece(item)) {
                        Ok(()) => {
                            self.phase = TPhase::Showing { item, since, equipped: now, reequips };
                            log("takeover_colour_reapply", &[("item", format!("{item:08x}")), ("after_ms", now.saturating_sub(equipped).to_string()), ("mode", "piece".into())]);
                        }
                        Err(e) => self.failed(item, "colour_reapply", e, log),
                    }
                    return;
                }
                if !gone || now.saturating_sub(equipped) < TAKEOVER_REEQUIP_MS {
                    return;
                }
                if reequips >= TAKEOVER_MAX_REEQUIP {
                    return self.failed(item, "reequip", GameError::Refused("wardrobe_keeps_replacing"), log);
                }
                match game.equip(piece(item)) {
                    Ok(()) => {
                        self.not_ready = 0;
                        self.phase = TPhase::Showing { item, since, equipped: now, reequips: reequips + 1 };
                        log("takeover_reequip", &[("item", format!("{item:08x}")), ("n", (reequips + 1).to_string())]);
                    }
                    Err(e) => self.failed(item, "reequip", e, log),
                }
            }
        }
    }
}
