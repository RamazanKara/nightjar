//! The workers' answers, applied on the UI thread: `Hosts::drain` and what each answer changes in the list.

use super::*;

impl Hosts {
    /// Applies queued events. Returns those the UI reacts to (pairing, quit) after the list
    /// has taken them in, and whether the stored hosts changed.
    #[cfg(test)]
    pub fn drain(&mut self, ctx: &egui::Context) -> (Vec<Event>, bool) {
        let (out, changed, _) = self.drain_tracked(ctx);
        (out, changed)
    }

    /// Like [`Self::drain`], also returning `drained_any` (`true` whenever any worker event was
    /// processed, including non-persisted updates like `Info`, `Apps`, `Art`, `ArtSharper`,
    /// `ArtFailed`, `ArtAway`, `GameInfo`, `Native`, and `FoundationProbe`).
    pub fn drain_tracked(&mut self, ctx: &egui::Context) -> (Vec<Event>, bool, bool) {
        let mut out = Vec::new();
        let mut changed = false;
        let mut drained_any = false;
        while let Ok(event) = self.events.try_recv() {
            drained_any = true;
            match event {
                Event::Info {
                    id,
                    seq,
                    address,
                    path,
                    result,
                } => {
                    let again = self.poll_landed(id, seq);
                    // An older answer than one already taken in describes a PC that has moved on.
                    // Only the answer to the newest poll ends Polling and Checking…: an older one
                    // that lands later says nothing of the check the user asked for since.
                    let newest = match self.get_mut(id) {
                        Some(host) if seq < host.info_seq => None,
                        Some(host) => {
                            host.info_seq = seq;
                            Some(seq >= host.poll_seq)
                        }
                        None => Some(false),
                    };
                    let mut check = false;
                    if let Some(newest) = newest {
                        changed |= self.apply_info(id, address, path, result);
                        // Taken in for its address only: the pinned check that follows ends Checking….
                        check = self.get_mut(id).is_some_and(|h| std::mem::take(&mut h.pinned_check));
                        if let Some(host) = self.get_mut(id).filter(|_| newest && !check) {
                            host.polling = false;
                            host.checking = false;
                        }
                        self.follow_native(id);
                        self.follow_classic(id);
                        self.check_foundation_probe(id);
                        self.follow_internet_play(id);
                    }
                    if again {
                        self.start_poll(id, Lane::Asked);
                    } else if check {
                        self.poll_one(id);
                    }
                }
                Event::InternetPlay { id, unique_id, result } => {
                    let Some(host) = self.get_mut(id) else { continue };
                    match result {
                        // Another PC answers at this address by now: the reply is not its.
                        Ok(text) if host.record.unique_id == unique_id => {
                            if host.record.internet_play.as_deref() != Some(text.as_str()) {
                                host.record.internet_play = Some(text);
                                crate::logfile::add_secrets(&host.record);
                                changed = true;
                            }
                        }
                        Ok(_) => {}
                        Err(e) => eprintln!("nightjar: the PC's internet play details could not be read: {e}"),
                    }
                }
                Event::FoundationProbe { id, unique_id, found } => {
                    if let Some(host) = self.get_mut(id) {
                        host.probing_foundation = false;
                        // Another PC answers at this address by now: the answer is not its.
                        if host.record.unique_id == unique_id {
                            host.foundation_probe = found;
                        }
                    }
                }
                Event::Discovered {
                    name,
                    addresses,
                    port,
                } => changed |= self.apply_discovery(name, addresses, port),
                Event::Remote { id, result } => match result {
                    Ok(Some(address)) => changed |= self.apply_remote_address(id, address),
                    Ok(None) => eprintln!("nightjar: STUN: no answer, the PC has no remote address yet"),
                    Err(e) => eprintln!("nightjar: STUN failed: {e}"),
                },
                Event::Invited { result, .. } => {
                    let applied = result.and_then(|redeemed| self.apply_invite(&redeemed).map(|id| (redeemed, id)));
                    let (result, id) = match applied {
                        Ok((redeemed, id)) => {
                            changed = true;
                            (Ok(redeemed), Some(id))
                        }
                        Err(why) => (Err(why), None),
                    };
                    out.push(Event::Invited { result, id });
                }
                Event::Paired {
                    id,
                    request,
                    result,
                } => {
                    if request != self.pairing_generation {
                        continue;
                    }
                    let id = self.canonical_id(id);
                    self.pairing = None;
                    if let (Ok(pem), Some(host)) = (&result, self.get_mut(id)) {
                        host.record.server_certificate = Some(pem.clone());
                        host.apps = Apps::NotLoaded;
                        changed = true;
                        self.poll_one(id);
                    }
                    out.push(Event::Paired { id, request, result });
                }
                Event::Apps { id, result } => {
                    let mut save = false;
                    if let Some(host) = self.get_mut(id) {
                        host.apps = match result {
                            Ok(mut apps) => {
                                apps.sort_by_key(|a| a.host_index.unwrap_or(u32::MAX));
                                // Home shows a paired PC's app list where it has no native library,
                                // and keeps it for when the PC is away.
                                if host.record.server_certificate.is_some() && !host.native_api() {
                                    save = host.set_classic_apps(Some(crate::config::ClassicApps::of(&apps)));
                                } else if host.native_api() {
                                    save = host.set_classic_apps(None);
                                }
                                Apps::Loaded(Arc::new(apps))
                            }
                            Err(e) => Apps::Failed(e),
                        };
                    }
                    if save && !self.classic_saves.contains(&id) {
                        self.classic_saves.push(id);
                    }
                }
                Event::ArtAway { id, app, version } => {
                    if let Some(host) = self.get_mut(id).filter(|h| h.art_versions.get(&app) == Some(&version)) {
                        // As a cover that was never asked for: the pages ask when the PC is up.
                        if matches!(host.art.get(&app), Some(Art::Loading)) {
                            Arc::make_mut(&mut host.art).remove(&app);
                        }
                    }
                }
                Event::ArtFailed { id, app, version } => {
                    if let Some(host) = self.get_mut(id).filter(|h| h.art_versions.get(&app) == Some(&version)) {
                        // The title for now, and the cover asked for again once the wait is over.
                        if matches!(host.art.get(&app), Some(Art::Loading)) {
                            Arc::make_mut(&mut host.art).insert(app, Art::Missing);
                            Arc::make_mut(&mut host.art_retry).insert(app, Instant::now() + ART_RETRY_INTERVAL);
                        }
                    }
                }
                Event::ArtSharper { id, app, version, image, sized } => {
                    let frame = self.art_frame;
                    let Some(host) = self.list.iter_mut().find(|h| h.id == id).filter(|h| h.art_versions.get(&app) == Some(&version)) else { continue };
                    // Only the last read asked for lands: `art_sized` names the scale it was asked
                    // for, and none means the cover shows all of its file already. An older read
                    // landing late (behind a newer scale's, or after the cover was loaded again)
                    // would make it blurrier and stay so.
                    if let Some(sized) = sized
                        && host.art_sized.get(&app).is_none_or(|&asked| sized < asked) {
                            continue;
                        }
                    // Still the cover it was loaded again for: one given up or replaced since is not.
                    if !matches!(host.art.get(&app), Some(Art::Ready(_))) {
                        continue;
                    }
                    let amb_id = host.ambient.get(&app).map(egui::TextureHandle::id);
                    let Some(Art::Ready(texture)) = Arc::make_mut(&mut host.art).get_mut(&app) else {
                        unreachable!()
                    };
                    let old_art_id = texture.id();
                    let sharp = ctx.load_texture(format!("art-{id}-{app}"), image, egui::TextureOptions::LINEAR);
                    crate::ambient::rebind_art(ctx, old_art_id, sharp.id(), amb_id);
                    *texture = sharp;
                    match sized {
                        Some(sized) => {
                            Arc::make_mut(&mut host.art_sized).insert(app, sized);
                        }
                        None => {
                            Arc::make_mut(&mut host.art_sized).remove(&app);
                        }
                    }
                    self.art_used.insert(texture.id(), frame);
                    self.art_landed = true;
                }
                Event::HeroArt { id, app, version, image } => {
                    let frame = self.art_frame;
                    let mut landed = None;
                    if let Some(host) = self
                        .get_mut(id)
                        .filter(|h| h.hero_art_versions.get(&app) == Some(&version))
                    {
                        let art = match image {
                            Some(image) => {
                                let texture = ctx.load_texture(
                                    format!("hero-art-{id}-{app}"),
                                    image,
                                    egui::TextureOptions::LINEAR,
                                );
                                landed = Some(texture.id());
                                Art::Ready(texture)
                            }
                            None => Art::Missing,
                        };
                        Arc::make_mut(&mut host.hero_art).insert(app, art);
                    }
                    if let Some(texture) = landed {
                        self.art_used.insert(texture, frame);
                        self.art_landed = true;
                    }
                }
                Event::HeroArtAway { id, app, version } => {
                    if let Some(host) = self
                        .get_mut(id)
                        .filter(|h| h.hero_art_versions.get(&app) == Some(&version))
                        && matches!(host.hero_art.get(&app), Some(Art::Loading))
                    {
                        Arc::make_mut(&mut host.hero_art).remove(&app);
                    }
                }
                Event::HeroArtFailed { id, app, version } => {
                    if let Some(host) = self
                        .get_mut(id)
                        .filter(|h| h.hero_art_versions.get(&app) == Some(&version))
                        && matches!(host.hero_art.get(&app), Some(Art::Loading))
                    {
                        Arc::make_mut(&mut host.hero_art).insert(app, Art::Missing);
                        Arc::make_mut(&mut host.hero_art_retry)
                            .insert(app, Instant::now() + ART_RETRY_INTERVAL);
                    }
                }
                Event::GameInfo(record) => self.game_info_landed(*record),
                Event::Art { id, app, version, image, ambient, prepared, sized } => {
                    let frame = self.art_frame;
                    let mut landed = None;
                    // No cover never replaces one of the same version that landed first (a
                    // SteamGridDB cover for a gap the PC left).
                    let keeps = |h: &Host| image.is_none() && matches!(h.art.get(&app), Some(Art::Ready(_)));
                    if let Some(host) = self.get_mut(id).filter(|h| h.art_versions.get(&app) == Some(&version) && !keeps(h)) {
                        let amb_id = match ambient {
                            Some(ambient) => {
                                Arc::make_mut(&mut host.ambient_glow).insert(app, crate::ambient::glow_of(&ambient));
                                let handle = ctx.load_texture(format!("ambient-{id}-{app}"), ambient, egui::TextureOptions::LINEAR);
                                let tex_id = handle.id();
                                Arc::make_mut(&mut host.ambient).insert(app, handle);
                                Some(tex_id)
                            }
                            None => {
                                Arc::make_mut(&mut host.ambient_glow).remove(&app);
                                Arc::make_mut(&mut host.ambient).remove(&app);
                                None
                            }
                        };
                        let art = match image {
                            Some(image) => {
                                let texture = ctx.load_texture(format!("art-{id}-{app}"), image, egui::TextureOptions::LINEAR);
                                if let Some(prepared) = prepared {
                                    crate::ambient::register_prepared(ctx, Some(texture.id()), amb_id, prepared);
                                }
                                landed = Some(texture.id());
                                Art::Ready(texture)
                            }
                            None => Art::Missing,
                        };
                        Arc::make_mut(&mut host.art).insert(app, art);
                        Arc::make_mut(&mut host.art_sized).remove(&app);
                        if let Some(sized) = sized.filter(|_| landed.is_some()) {
                            Arc::make_mut(&mut host.art_sized).insert(app, sized);
                        }
                    }
                    // It was asked for because it is on screen: not the first to go for room.
                    if let Some(texture) = landed {
                        self.art_used.insert(texture, frame);
                        self.art_landed = true;
                    }
                }
                Event::Native { id, epoch, seq, result } => {
                    let mut reload_apps = false;
                    let mut save = false;
                    let mut wake_relay_sync = None;
                    let mut sync_hub = false;
                    // A read that started before an unpair says nothing about the PC now.
                    if let Some(host) = self.get_mut(id).filter(|h| h.native_epoch == epoch && h.record.server_certificate.is_some()) {
                        host.native.loading = false;
                        let newest = seq > host.action_seq;
                        match result {
                            Ok(read) => {
                                let read = *read;
                                host.native.error = None;
                                host.native.pairing_requests = read.pairing_requests;
                                if let Some(capabilities) = read.capabilities {
                                    host.native.update = read.update;
                                    if let Some(info) = host.info.as_mut() {
                                        merge_native(info, Some(&capabilities));
                                        sync_hub = info.capabilities.has(Feature::HubSync);
                                    }
                                    host.native.capabilities = Some(capabilities);
                                    host.refresh_native_hub_view();
                                }
                                if let Some(sync) = read.wake_relay {
                                    wake_relay_sync = Some((host.record.unique_id.clone(), sync));
                                }
                                if let Some((macs, broadcasts)) = read.wake
                                    && (host.record.wake_macs != macs || host.record.wake_broadcasts != broadcasts) {
                                        host.record.wake_macs = macs;
                                        host.record.wake_broadcasts = broadcasts;
                                        changed = true;
                                    }
                                if let Some(NativeLibrary { library, last_played, playtime_minutes, collections, extra: _ }) = read.library {
                                    // The classic list a launch goes through follows the library.
                                    reload_apps = !host.native.library_live
                                        || host.native.library.as_ref().is_none_or(|old| old.revision != library.revision);
                                    save = host.native.library.as_deref() != Some(&library)
                                        || host.native.last_played.as_ref() != &last_played
                                        || host.native.playtime_minutes.as_ref() != &playtime_minutes
                                        || host.native.collections.as_ref() != &collections;
                                    host.native.library = Some(Arc::new(library));
                                    host.native.last_played = Arc::new(last_played);
                                    host.native.playtime_minutes = Arc::new(playtime_minutes);
                                    host.native.collections = Arc::new(collections);
                                    host.native.library_live = true;
                                }
                                match read.session {
                                    // A session read before an action landed is older than its answer.
                                    Ok(_) if !newest => {}
                                    Ok(session) => {
                                        host.native.session = Some(session);
                                        host.session_seq = seq;
                                    }
                                    Err(e) => host.native.error = Some(trf("The session could not be read. {}", &[&e])),
                                }
                            }
                            Err(e) => {
                                host.native.pairing_requests.clear();
                                host.native.error = Some(e);
                            }
                        }
                    }
                    if let Some((uid, sync)) = wake_relay_sync {
                        self.wake_relay_keys.apply(&uid, sync);
                    }
                    if save && !self.library_saves.contains(&id) {
                        self.library_saves.push(id);
                    }
                    if reload_apps {
                        self.load_apps(id);
                    }
                    if sync_hub {
                        self.sync_hub(id);
                    }
                }
                Event::Session { id, action, result } => {
                    if let Some(host) = self.get_mut(id) {
                        host.native.acting = false;
                        if let Ok(session) = &result {
                            host.native.session = Some((**session).clone());
                            host.native_seq += 1;
                            host.action_seq = host.native_seq;
                        }
                    }
                    self.refresh_after_exit(id);
                    out.push(Event::Session { id, action, result });
                }
                Event::Quit { id, result } => {
                    self.refresh_after_exit(id);
                    out.push(Event::Quit { id, result });
                }
                Event::Wake { id, run, result } => {
                    self.poll_one(id);
                    out.push(Event::Wake { id, run, result });
                }
                event @ Event::WakeProgress { .. } => out.push(event),
                Event::WakeRelayDone { id, run, name, outcome, relays } => {
                    if self.wake_cancel.as_ref().is_some_and(|(hid, r, _)| *hid == id && *r == run) {
                        self.wake_cancel = None;
                    }
                    if outcome != super::wake_relay::Outcome::Cancelled {
                        self.poll_one(id);
                    }
                    out.push(Event::WakeRelayDone { id, run, name, outcome, relays });
                }
                event @ Event::Sleep { .. } => out.push(event),
                event @ Event::PcPower { .. } => out.push(event),
                Event::PairingAnswer { id, request, name, denied, result } => {
                    // Whatever the answer, that request is over; the device asks again with a new PIN.
                    if let Some(host) = self.get_mut(id) {
                        host.native.pairing_requests.retain(|r| r.id != request);
                    }
                    self.refresh_native(id, false);
                    out.push(Event::PairingAnswer { id, request, name, denied, result });
                }
                event @ Event::SelectRead { .. } => out.push(event),
                event @ Event::StreamMoved { .. } => out.push(event),
                event @ Event::MoveWatched { .. } => out.push(event),
                event @ Event::ContinueHere { .. } => out.push(event),
                Event::HostUpdate { id, name, result } => {
                    if matches!(result, Ok(UpdateStep::Back(_))) {
                        self.poll_one(id);
                    }
                    // Under way: the menu offers no second install until the next read says.
                    if let (Ok(UpdateStep::Started(_)), Some(update)) =
                        (&result, self.get_mut(id).and_then(|host| host.native.update.as_mut()))
                    {
                        update.phase = "installing".into();
                    }
                    out.push(Event::HostUpdate { id, name, result });
                }
                Event::Action { id, result } => {
                    self.refresh_after_exit(id);
                    self.load_apps(id);
                    out.push(Event::Action { id, result });
                }
                Event::HubSync { id, epoch, seq, engine, cover_etags, updated_covers } => {
                    let mut resync = false;
                    let mut conflict_out = None;
                    if let Some(host) = self.get_mut(id).filter(|h| h.native_epoch == epoch) {
                        host.hub_inflight = false;
                        resync = std::mem::take(&mut host.hub_resync_pending);
                        if host.hub_seq == seq && host.record.server_certificate.is_some() {
                            let conflict_appeared = host.hub_engine.conflict.is_none() && engine.conflict.is_some();
                            host.hub_engine = *engine;
                            host.hub_cover_etags = cover_etags;
                            host.refresh_native_hub_view();
                            if !updated_covers.is_empty() {
                                let art = Arc::make_mut(&mut host.art);
                                let hero_art = Arc::make_mut(&mut host.hero_art);
                                let versions = Arc::make_mut(&mut host.art_versions);
                                let hero_versions = Arc::make_mut(&mut host.hero_art_versions);
                                let ambient = Arc::make_mut(&mut host.ambient);
                                let glow = Arc::make_mut(&mut host.ambient_glow);
                                let sized = Arc::make_mut(&mut host.art_sized);
                                let retry = Arc::make_mut(&mut host.art_retry);
                                let hero_retry = Arc::make_mut(&mut host.hero_art_retry);
                                for app in &updated_covers {
                                    let app = *app as i32;
                                    art.remove(&app);
                                    hero_art.remove(&app);
                                    versions.remove(&app);
                                    hero_versions.remove(&app);
                                    ambient.remove(&app);
                                    glow.remove(&app);
                                    sized.remove(&app);
                                    retry.remove(&app);
                                    hero_retry.remove(&app);
                                }
                            }
                            if conflict_appeared {
                                conflict_out = Some(Event::HubSync {
                                    id,
                                    epoch,
                                    seq,
                                    engine: Box::new(host.hub_engine.clone()),
                                    cover_etags: Default::default(),
                                    updated_covers,
                                });
                            }
                        } else if host.record.server_certificate.is_some() {
                            resync = true;
                        }
                    }
                    if let Some(ev) = conflict_out {
                        out.push(ev);
                    }
                    if resync {
                        self.sync_hub(id);
                    }
                }
                Event::Unpaired { id, result } => {
                    // The PC may be gone by now (removed right after): nothing to tell then.
                    if self.get(id).is_some() {
                        // Unpaired, or the PC never knew this device: either way it is unpaired.
                        if now_unpaired(&result) {
                            self.forget_pairing(id);
                            changed = true;
                        }
                        out.push(Event::Unpaired { id, result });
                    }
                }
            }
        }
        (out, changed, drained_any)
    }

    /// A PC that was just checked and has the native API: read it, and have the classic app
    /// list ready, because a launch goes through that list.
    fn follow_native(&mut self, id: u64) {
        let Some(host) = self.get(id) else { return };
        if host.reach != Reach::Online || !host.paired() || !host.native_api() {
            return;
        }
        let apps = matches!(host.apps, Apps::NotLoaded);
        // Just after an exit the library's running flags change too: read it again every few seconds.
        let recheck = host.library_recheck_due(Instant::now());
        self.refresh_native(id, recheck);
        if apps {
            self.load_apps(id);
        }
    }

    /// A paired PC that was just checked and has no native API: read its app list once per run,
    /// so Home shows its games and a start from Home has the list it goes through.
    fn follow_classic(&mut self, id: u64) {
        let Some(host) = self.get(id) else { return };
        if host.reach == Reach::Online && host.paired() && host.info.is_some() && !host.native_api() && matches!(host.apps, Apps::NotLoaded) {
            self.load_apps(id);
        }
    }

    /// Reads the PC's internet play reply while it is reached on its own network and offers
    /// it, at most every `INTERNET_READ_INTERVAL`: the device keeps it for when it is away.
    fn follow_internet_play(&mut self, id: u64) {
        let Some(identity) = self.identity.clone() else { return };
        let Some(host) = self.get_mut(id) else { return };
        let Some(info) = host.info.as_ref() else { return };
        let offered = info.paired && info.capabilities.has(Feature::InternetPlay);
        let due = host.internet_read.is_none_or(|at| at.elapsed() >= INTERNET_READ_INTERVAL);
        if host.reach != Reach::Online || !offered || !due || host.via_remote.is_some() {
            return;
        }
        host.internet_read = Some(Instant::now());
        let capabilities = info.capabilities.clone();
        let record = host.connect_record();
        self.spawn("internet-play", move || {
            let result = client_for(&identity, &record, &record.address).and_then(|c| {
                c.internet_play(&capabilities).map(|(text, _)| text).map_err(|e| e.to_string())
            });
            Some(Event::InternetPlay { id, unique_id: record.unique_id.clone(), result })
        });
    }

    fn check_foundation_probe(&mut self, id: u64) {
        let Some(identity) = self.identity.clone() else { return };
        let Some(host) = self.get_mut(id) else { return };
        let candidate = host.info.as_ref().is_some_and(|i| {
            !i.capabilities.has(Feature::PyroWaveBandwidthProbe) && crate::network_test::has_foundation_probe(i)
        });
        if host.reach != Reach::Online || !candidate || host.foundation_probe.is_some() || host.probing_foundation {
            return;
        }
        host.probing_foundation = true;
        let record = host.connect_record();
        self.spawn("network-capabilities", move || {
            let found = match client_for(&identity, &record, &record.address).map(|c| c.network_capabilities()) {
                Ok(Ok(capabilities)) => match capabilities.probe_bytes() {
                    Ok(_) => Some(true),
                    Err(e) => {
                        eprintln!("nightjar: the PC's bandwidth test is not offered: {e}");
                        Some(false)
                    }
                },
                Ok(Err(nightjar_core::http::Error::Io(e))) => {
                    eprintln!("nightjar: could not ask the PC for its bandwidth test: {e}");
                    None
                }
                Ok(Err(nightjar_core::http::Error::Cancelled)) => None,
                // 404 and the like: stock Sunshine, Apollo or Vibepollo.
                Ok(Err(e)) => {
                    eprintln!("nightjar: the PC has no bandwidth test of its own: {e}");
                    Some(false)
                }
                Err(e) => {
                    eprintln!("nightjar: could not ask the PC for its bandwidth test: {e}");
                    None
                }
            };
            Some(Event::FoundationProbe { id, unique_id: record.unique_id, found })
        });
    }

    pub(super) fn apply_info(&mut self, id: u64, address: String, path: InfoPath, result: Result<Box<ServerInfo>, String>) -> bool {
        let mut changed = false;
        let Some(index) = self.list.iter().position(|h| h.id == id) else {
            return false;
        };
        // A newly found address may belong to a host already listed under another one.
        if let Ok(info) = &result {
            if let Some(certificate) = self.link_claims.get(&id)
                && !info.unique_id.is_empty()
                    && self.list.iter().any(|h| h.id != id && h.record.unique_id == info.unique_id && pins_another(&h.record, certificate))
                {
                    self.drop_link_claiming_known_pc(id);
                    return true;
                }
            let colliding_certs = |a: &Host, b: &Host| {
                matches!(
                    (&a.record.server_certificate, &b.record.server_certificate),
                    (Some(ca), Some(cb)) if ca != cb
                )
            };
            if let Some(other) = self
                .list
                .iter()
                .position(|h| {
                    h.id != id
                        && !h.record.unique_id.is_empty()
                        && h.record.unique_id == info.unique_id
                        && !colliding_certs(h, &self.list[index])
                })
            {
                let (keep, drop) = if self.list[other].record.server_certificate.is_some()
                    || !self.list[index].record.server_certificate.is_some()
                {
                    (other, index)
                } else {
                    (index, other)
                };
                let dropped = self.list[drop].record.clone();
                let keep_id = self.list[keep].id;
                let kept = &mut self.list[keep].record;
                if kept.server_certificate.is_none() {
                    kept.server_certificate = dropped.server_certificate;
                }
                // The PC keeps the port it is listed under. It answered on the dropped one's too,
                // so a sighting there is that PC from now on, also after Nightjar restarts.
                let own = http_port(kept.http_port);
                for port in std::iter::once(dropped.http_port).chain(dropped.other_http_ports.iter().copied()).map(http_port) {
                    if port != own && !kept.other_http_ports.contains(&port) {
                        kept.other_http_ports.push(port);
                    }
                }
                kept.manual |= dropped.manual;
                if kept.alias.is_none() {
                    kept.alias = dropped.alias;
                }
                if kept.pace.is_none() { kept.pace = dropped.pace; }
                if kept.wake_macs.is_empty() && kept.wake_broadcasts.is_empty() {
                    kept.wake_macs = dropped.wake_macs;
                    kept.wake_broadcasts = dropped.wake_broadcasts;
                }
                for mac in dropped.own_wake_macs {
                    if !kept.own_wake_macs.contains(&mac) {
                        kept.own_wake_macs.push(mac);
                    }
                }
                if kept.settings.is_none() {
                    kept.settings = dropped.settings;
                }
                for (key, settings) in dropped.app_settings {
                    kept.app_settings.entry(key).or_insert(settings);
                }
                kept.quit_on_leave.extend(dropped.quit_on_leave);
                for a in std::iter::once(dropped.address).chain(dropped.other_addresses) {
                    if a != kept.address && !kept.other_addresses.contains(&a) {
                        kept.other_addresses.push(a);
                    }
                }
                if kept.local_endpoint.is_none() { kept.local_endpoint = dropped.local_endpoint; }
                if kept.manual_endpoint.is_none() { kept.manual_endpoint = dropped.manual_endpoint; }
                if kept.ipv6_endpoint.is_none() { kept.ipv6_endpoint = dropped.ipv6_endpoint; }
                if kept.remote_address.is_none() {
                    kept.remote_address = dropped.remote_address;
                    if kept.remote_endpoint.is_none() { kept.remote_endpoint = dropped.remote_endpoint; }
                }
                if kept.pinned_endpoint.is_none() && kept.pinned_address.is_some() {
                    kept.pinned_endpoint = dropped.pinned_endpoint;
                }
                let gone = self.list.remove(drop).id;
                self.record_merge(gone, keep_id);
                if let Some((pair_id, _)) = &mut self.pairing
                    && *pair_id == gone
                {
                    *pair_id = keep_id;
                }
                if let Some(claim) = self.link_claims.remove(&gone) {
                    self.link_claims.entry(keep_id).or_insert(claim);
                }
                self.drop_workers(gone);
                changed = true;
                let index = self.list.iter().position(|h| h.id == keep_id).unwrap_or(0);
                changed |= self.store_info(index, address, path, result);
                // The sighting's poll is over with it: the kept PC is asked over pinned HTTPS now.
                if keep_id != id && self.get_mut(keep_id).is_some_and(|h| std::mem::take(&mut h.pinned_check)) {
                    self.poll_one(keep_id);
                }
                return changed;
            }
        }
        changed |= self.store_info(index, address, path, result);
        changed
    }

    fn store_info(&mut self, index: usize, address: String, path: InfoPath, result: Result<Box<ServerInfo>, String>) -> bool {
        let mut forget_uid: Option<String> = None;
        let mut clear_hub_id: Option<String> = None;
        let host = &mut self.list[index];
        let mut changed = false;
        match result {
            // A plain HTTP answer for a paired PC: a sighting at a new address (a new DHCP lease, new
            // IPv6 addresses after a reboot) merged into it, or a poll that left before the pairing
            // ended. Hosts say "not paired" over HTTP whatever they hold, so that is not the PC
            // forgetting this device: only the address is taken, and the PC is asked again over
            // pinned HTTPS for the rest.
            Ok(_) if path == InfoPath::Plain && host.record.server_certificate.is_some() => {
                if !away_address(&host.record, &address) {
                    changed |= move_to(&mut host.record, &address);
                }
                host.pinned_check = true;
                return changed;
            }
            Ok(info) => {
                host.reach = Reach::Online;
                host.error = None;
                // The remote address answers only when none of the PC's own did: requests go
                // there for now, but the PC stays under its own, so the next poll at home finds
                // it on the LAN again rather than through the router.
                let remote = away_address(&host.record, &address);
                host.via_remote = (remote && host.record.address != address && host.record.pinned_address.is_none())
                    .then(|| address.clone());
                if !remote {
                    changed |= move_to(&mut host.record, &address);
                }
                if host.record.unique_id != info.unique_id {
                    // Another PC answers at this address: what the old one said and allowed is not its.
                    if !host.record.unique_id.is_empty() {
                        forget_uid = Some(host.record.unique_id.clone());
                        clear_hub_id = Some(host.record.unique_id.clone());
                        host.record.notices.clear();
                        host.record.other_http_ports.clear();
                        host.record.full_chroma = Default::default();
                    }
                    host.native = Native::default();
                    host.reset_hub_state();
                    host.set_classic_apps(None);
                    host.native_epoch += 1;
                    host.foundation_probe = None;
                }
                if host.record.unique_id != info.unique_id || host.record.name != info.hostname {
                    host.record.unique_id = info.unique_id.clone();
                    host.record.name = info.hostname.clone();
                    changed = true;
                }
                if host.record.https_port != info.https_port {
                    host.record.https_port = info.https_port;
                    changed = true;
                }
                if host.record.mac.is_none() && info.mac_address.is_some() {
                    host.record.mac = info.mac_address.clone();
                    changed = true;
                }
                // The PC's own ExternalIP replaces a STUN answer (Moonlight V+ PC's NvComputer).
                if let Some(external) = info.external_ip.as_deref().and_then(public_ipv4)
                    && host.record.remote_address.as_deref() != Some(external.as_str()) {
                        let port = http_port(host.record.http_port);
                        host.record.set_remote_endpoint(external, port);
                        changed = true;
                    }
                // The host forgot this client: drop the pin so the user can pair again. Only the
                // pinned host's own word counts (its HTTPS answer, or its refusal of this client).
                if host.record.server_certificate.is_some()
                    && nightjar_policy::hosts::should_clear_cert_on_unpair(
                        info.paired,
                        path == InfoPath::Plain,
                        path != InfoPath::CertificateMismatch,
                    )
                {
                    if !host.record.unique_id.is_empty() {
                        if forget_uid.is_none() {
                            forget_uid = Some(host.record.unique_id.clone());
                        }
                        clear_hub_id = Some(host.record.unique_id.clone());
                    }
                    host.record.server_certificate = None;
                    host.apps = Apps::NotLoaded;
                    // Its grants (folders, files, USB, co-op) went with the pairing; a read in flight is dropped.
                    host.native = Native::default();
                    host.reset_hub_state();
                    host.set_classic_apps(None);
                    host.native_epoch += 1;
                    changed = true;
                }
                host.record.sync_slots_from_shared();
                crate::logfile::add_secrets(&host.record);
                // Serverinfo alone says nothing of the native features: keep the last native read's.
                let mut info = *info;
                merge_native(&mut info, host.native.capabilities.as_ref());
                host.info = Some(info);
            }
            Err(e) => {
                host.reach = Reach::Offline;
                host.error = Some(e);
            }
        }
        host.sync_classic();
        if let Some(uid) = forget_uid
            && !self.list.iter().any(|h| h.paired() && h.record.unique_id == uid)
        {
            self.wake_relay_keys.forget(&uid);
        }
        if let (Some(dir), Some(uid)) = (&self.store_dir, clear_hub_id) {
            super::hub_cache::clear_host_cache(dir, &uid);
        }
        changed
    }

    /// Takes in an mDNS sighting. True when a listed PC's stored address changed.
    pub(super) fn apply_discovery(&mut self, name: String, addresses: Vec<IpAddr>, port: u16) -> bool {
        let Some(first) = addresses.first() else {
            return false;
        };
        let texts: Vec<String> = addresses.iter().map(IpAddr::to_string).collect();
        // A PC is an address and a port: another port on the same address is another PC (a
        // second host on that machine, or one added by hand with its own port), until it
        // answers with a listed PC's unique ID.
        let port = http_port(port);
        let at_address = |h: &Host| texts.contains(&h.record.address) || h.record.other_addresses.iter().any(|a| texts.contains(a));
        let listed = self
            .list
            .iter()
            .position(|h| http_port(h.record.http_port) == port && at_address(h))
            .or_else(|| self.list.iter().position(|h| h.record.other_http_ports.contains(&port) && at_address(h)));
        if let Some(host) = listed.map(|at| &mut self.list[at]) {
            if host.record.name.is_empty() {
                host.record.name = name;
                crate::logfile::add_secrets(&host.record);
            }
            // Seen on this network: its own address reaches it again, not the router's.
            host.via_remote = None;
            let record = &mut host.record;
            if record.pinned_address.is_none() && record.remote_address.as_ref() == Some(&record.address)
                && let Some(at) = record.other_addresses.iter().position(|a| texts.contains(a)) {
                    let promoted = record.other_addresses.remove(at);
                    let port = http_port(record.http_port);
                    record.set_primary_endpoint(&promoted, port);
                    record.address = promoted;
                    return true;
                }
            return false;
        }
        let id = self.insert(HostRecord {
            name,
            address: first.to_string(),
            other_addresses: texts[1..].to_vec(),
            http_port: port,
            ..Default::default()
        });
        if first.is_ipv4() {
            self.find_remote_address(id);
        }
        self.poll_one(id);
        false
    }

    /// Takes a STUN answer as the PC's remote address. The PC's own ExternalIP, once it has
    /// answered with one, stays.
    fn apply_remote_address(&mut self, id: u64, address: Ipv4Addr) -> bool {
        let Some(host) = self.get_mut(id) else { return false };
        if host.info.as_ref().and_then(|i| i.external_ip.as_deref()).and_then(public_ipv4).is_some() {
            return false;
        }
        let address = address.to_string();
        if host.record.remote_address.as_deref() == Some(address.as_str()) {
            return false;
        }
        let port = http_port(host.record.http_port);
        host.record.set_remote_endpoint(address, port);
        host.record.sync_slots_from_shared();
        crate::logfile::add_secrets(&host.record);
        true
    }
}

/// Makes `address` the PC's own, keeping the old one among its others. A pinned PC keeps its
/// address: an answer from another one was still in flight when the user pinned it. True when the
/// record changed.
fn move_to(record: &mut HostRecord, address: &str) -> bool {
    if record.address == address || record.pinned_address.is_some() {
        return false;
    }
    let old = std::mem::replace(&mut record.address, address.to_owned());
    record.other_addresses.retain(|a| a != address);
    // An older build kept the remote address as the PC's own: it stays the remote one.
    if !record.other_addresses.contains(&old) && record.remote_address.as_ref() != Some(&old) {
        record.other_addresses.push(old);
    }
    let port = http_port(record.http_port);
    record.set_primary_endpoint(address, port);
    true
}

#[cfg(test)]
mod drain_tracked_tests {
    use super::*;

    #[test]
    fn drain_tracked_reports_non_persisted_worker_events_and_empty_polls() {
        let ctx = egui::Context::default();
        let mut hosts = Hosts::without_discovery(
            vec![HostRecord {
                unique_id: "uid-1".into(),
                name: "TestPC".into(),
                address: "127.0.0.1".into(),
                http_port: 47989,
                ..Default::default()
            }],
            Arc::new(|| {}),
        );
        let id = hosts.list[0].id;

        // Nothing queued -> drained_any is false; no identity -> poll_tracked is false.
        let (events, changed, drained_any) = hosts.drain_tracked(&ctx);
        assert!(events.is_empty());
        assert!(!changed);
        assert!(!drained_any);
        assert!(!hosts.poll_tracked(true, None));

        // Non-persisted worker events (`Apps`, `FoundationProbe`, `ArtAway`) leave `events` empty
        // and `changed == false`, yet MUST report `drained_any == true` so the launcher repaints.
        hosts
            .sender
            .send(Event::Apps { id, result: Ok(vec![]) })
            .unwrap();
        let (events, changed, drained_any) = hosts.drain_tracked(&ctx);
        assert!(events.is_empty());
        assert!(!changed);
        assert!(drained_any, "Apps event must set drained_any");

        hosts
            .sender
            .send(Event::FoundationProbe {
                id,
                unique_id: "uid-1".into(),
                found: Some(true),
            })
            .unwrap();
        let (events, changed, drained_any) = hosts.drain_tracked(&ctx);
        assert!(events.is_empty());
        assert!(!changed);
        assert!(drained_any, "FoundationProbe event must set drained_any");

        hosts
            .sender
            .send(Event::ArtAway {
                id,
                app: 42,
                version: "v1".into(),
            })
            .unwrap();
        let (events, changed, drained_any) = hosts.drain_tracked(&ctx);
        assert!(events.is_empty());
        assert!(!changed);
        assert!(drained_any, "ArtAway event must set drained_any");

        // Next drain with empty channel reports drained_any == false again.
        let (_, _, drained_any) = hosts.drain_tracked(&ctx);
        assert!(!drained_any);
    }
}
