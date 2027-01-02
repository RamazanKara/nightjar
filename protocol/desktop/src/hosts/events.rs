//! The workers' answers, applied on the UI thread: `Hosts::drain` and what each answer changes in the list.

use nightjar_policy::hosts::{drop_former_addresses, is_link_local};

use super::found::MOST_ADDRESSES;
use super::*;

impl Hosts {
    /// Applies queued events. Returns those the UI reacts to (pairing, quit) after the list
    /// has taken them in, and whether the stored hosts changed.
    #[cfg(test)]
    pub fn drain(&mut self, ctx: &egui::Context) -> (Vec<Event>, bool) {
        let (out, changed, _) = self.drain_tracked(ctx);
        (out, changed)
    }

    /// Applies queued events while a stream covers the launcher. Returns those `wanted` and whether
    /// any came. The others wait for the launcher's next look, as they do while nobody drains; so
    /// does saving the stored hosts, which no frame of a stream has to wait for.
    pub fn drain_behind_stream(
        &mut self,
        ctx: &egui::Context,
        wanted: impl Fn(&Event) -> bool,
    ) -> (Vec<Event>, bool) {
        let (mut waiting, unsaved) = std::mem::take(&mut self.kept);
        let (events, changed, drained_any) = self.drain_tracked(ctx);
        let (taken, others): (Vec<_>, Vec<_>) = events.into_iter().partition(wanted);
        waiting.extend(others);
        self.kept = (waiting, unsaved || changed);
        (taken, drained_any)
    }

    /// Like [`Self::drain`], also returning `drained_any` (`true` whenever any worker event was
    /// processed, including non-persisted updates like `Info`, `Apps`, `Art`, `ArtSharper`,
    /// `ArtFailed`, `ArtAway`, `GameInfo`, `Native`, and `FoundationProbe`).
    pub fn drain_tracked(&mut self, ctx: &egui::Context) -> (Vec<Event>, bool, bool) {
        let (mut out, mut changed) = std::mem::take(&mut self.kept);
        let mut drained_any = changed || !out.is_empty();
        while let Ok(event) = self.events.try_recv() {
            drained_any = true;
            let mut resolved = None;
            let mut met = String::new();
            let event = match event {
                Event::Library {
                    mut selection,
                    cancel,
                    moved,
                    id,
                    epoch,
                    result,
                } => {
                    let event = Event::Apps { id, epoch, result };
                    if cancel.is_cancelled() {
                        continue;
                    }
                    if !selection.current(self, &event)
                        || !self
                            .get(id)
                            .is_some_and(|h| h.reach == Reach::Online && h.native_epoch == epoch)
                    {
                        if let Some(h) = self
                            .get_mut(id)
                            .filter(|h| h.native_epoch == epoch && matches!(h.apps, Apps::Loading))
                        {
                            h.apps = Apps::NotLoaded;
                        }
                        continue;
                    }
                    if let Some((address, info)) = moved {
                        // A poll of the failed route may still be on its way back.
                        if let Some(host) = self.get_mut(id) {
                            host.poll_seq += 1;
                            host.info_seq = host.poll_seq;
                            host.polling = false;
                            host.checking = false;
                        }
                        changed |=
                            self.apply_selected_info(id, address, InfoPath::Pinned, Ok(info), None);
                    }
                    event
                }
                Event::Checked(mut selection, event) => {
                    let strangers = std::mem::take(&mut selection.strangers);
                    if let Some(from) = selection.source.as_ref().filter(|_| !strangers.is_empty())
                    {
                        let port = from.entry.shared.http_port;
                        changed |= self.pass_on_sighting(from.id, port, strangers);
                    }
                    if selection.current(self, &event) {
                        met = selection.server;
                        resolved = selection.key.map(|key| (key, selection.migrate));
                        *event
                    } else {
                        match *event {
                            Event::Info { id, seq, .. } | Event::LanMiss { id, seq } => {
                                // Two sightings may have started before either knew
                                // the server ID. Retry against the new owner, never
                                // against a replacement for a forgotten record.
                                let again = self.poll_landed(id, seq);
                                let forgotten =
                                    selection.peers.iter().any(|p| self.get(p.id).is_none());
                                if let Some(host) = self.get_mut(id).filter(|h| seq >= h.poll_seq) {
                                    host.polling = false;
                                    host.checking = false;
                                    if !forgotten && host.record.unique_id.is_empty() {
                                        self.poll_one(id);
                                    } else {
                                        self.fail_pending_pair(id, PAIR_UNVERIFIED);
                                    }
                                }
                                if again {
                                    self.start_poll(id, Lane::Asked);
                                }
                                continue;
                            }
                            // What went wrong by itself says more than the change meanwhile.
                            Event::Paired {
                                id,
                                request,
                                result,
                            } => Event::Paired {
                                id,
                                request,
                                result: result.and(Err(PAIR_UNVERIFIED.into())),
                            },
                            Event::Unpaired { id, .. } => Event::Unpaired {
                                id,
                                result: Err(UNPAIR_FAILED.into()),
                            },
                            Event::Invited { result, .. } => {
                                let gone = selection
                                    .peers
                                    .iter()
                                    .any(|p| self.get(self.canonical_id(p.id)).is_none());
                                let why = if gone {
                                    tr("This PC is no longer in your list.")
                                } else {
                                    tr(INVITE_KNOWN_PC)
                                };
                                Event::Invited {
                                    id: None,
                                    result: result.and(Err(why.into())),
                                }
                            }
                            _ => continue,
                        }
                    }
                }
                event => event,
            };
            match event {
                Event::Library { .. } | Event::Checked(..) => {
                    unreachable!("worker envelopes are never nested")
                }
                Event::LanMiss { id, seq } => {
                    // A miss must not supersede a slower full poll's answer.
                    if self.poll_landed(id, seq) {
                        self.start_poll(id, Lane::Asked);
                    } else if let Some(host) = self.get_mut(id).filter(|h| h.poll_seq == seq) {
                        host.polling = false;
                    }
                }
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
                        let answered = result.is_ok();
                        let wrong_link_id = matches!(&self.pending_pair, Some((target, Secret::Link(link)))
                            if target.id == id && !link.unique_id.is_empty() && result.as_ref().is_ok_and(|info| link.unique_id != info.unique_id));
                        if (wrong_link_id
                            || result.as_deref().is_err_and(|e| e == ANOTHER_PC_ANSWERS))
                            && self.link_claims.contains_key(&id)
                            && self.get(id).is_some_and(|h| h.record.unique_id.is_empty())
                        {
                            self.drop_link_claiming_known_pc(id);
                            changed = true;
                            continue;
                        }
                        changed |= self.apply_selected_info(id, address, path, result, resolved);
                        if answered {
                            self.resume_pairing(id);
                        } else if !again {
                            self.fail_pending_pair(id, PAIR_NETWORK);
                        }
                        if answered || !again {
                            changed |= self.settle_added(id, answered, &met);
                            changed |= self.beside_usual(id, answered);
                        }
                        // Taken in for its address only: the pinned check that follows ends Checking….
                        check = self
                            .get_mut(id)
                            .is_some_and(|h| std::mem::take(&mut h.pinned_check));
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
                Event::InternetPlay {
                    id,
                    epoch,
                    unique_id,
                    result,
                } => {
                    let Some(host) = self.get_mut(id) else {
                        continue;
                    };
                    match result {
                        // Another PC answers at this address by now: the reply is not its.
                        Ok(text)
                            if host.native_epoch == epoch && host.record.unique_id == unique_id =>
                        {
                            let text = nightjar_core::http::merge_pending_networks(
                                host.record.internet_play.as_deref(),
                                text,
                            );
                            if host.record.internet_play.as_deref() != Some(text.as_str()) {
                                host.record.internet_play = Some(text);
                                crate::logfile::add_secrets(&host.record);
                                changed = true;
                            }
                        }
                        Ok(_) => {}
                        Err(e) => eprintln!(
                            "nightjar: the PC's internet play details could not be read: {e}"
                        ),
                    }
                }
                Event::FoundationProbe {
                    id,
                    epoch,
                    unique_id,
                    found,
                } => {
                    if let Some(host) = self.get_mut(id) {
                        host.probing_foundation = false;
                        // Another PC answers at this address by now: the answer is not its.
                        if host.native_epoch == epoch && host.record.unique_id == unique_id {
                            host.foundation_probe = found;
                        }
                    }
                }
                Event::Discovered {
                    name,
                    addresses,
                    port,
                } => changed |= self.apply_discovery(name, addresses, port),
                Event::Beside { id, port } => changed |= self.beside_answered(id, port),
                Event::Remote { id, result } => {
                    let waiting = self.wan_waiting.take().unwrap_or_default();
                    let answer = result.as_ref().ok().copied().flatten();
                    self.wan = Some((Instant::now(), answer));
                    match result {
                        Ok(Some(address)) => {
                            for id in std::iter::once(id).chain(waiting) {
                                changed |= self.apply_remote_address(id, address);
                            }
                        }
                        Ok(None) => {
                            eprintln!("nightjar: STUN: no answer, the PC has no remote address yet")
                        }
                        Err(e) => eprintln!("nightjar: STUN failed: {e}"),
                    }
                }
                Event::InviteCode(code) => {
                    out.push(Event::InviteCode(code));
                }
                Event::Invited { result, .. } => {
                    let applied = result
                        .and_then(|redeemed| self.apply_invite(&redeemed).map(|id| (redeemed, id)));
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
                    self.link_claims.remove(&id);
                    // A PC with a new certificate: what the old pairing brought goes with it.
                    if let (Ok(pem), Some(host)) = (&result, self.get(id))
                        && host
                            .record
                            .server_certificate
                            .as_ref()
                            .is_some_and(|c| c != pem)
                    {
                        self.forget_pairing(id);
                    }
                    if let (Ok(pem), Some(host)) = (&result, self.get_mut(id)) {
                        host.renewed = false;
                        host.record.server_certificate = Some(pem.clone());
                        host.invalidate_identity();
                        host.apps = Apps::NotLoaded;
                        changed = true;
                        self.poll_one(id);
                    }
                    out.push(Event::Paired {
                        id,
                        request,
                        result,
                    });
                }
                Event::Apps { id, epoch, result } => {
                    let mut save = false;
                    if let Some(host) = self.get_mut(id).filter(|h| h.native_epoch == epoch) {
                        host.apps = match result {
                            Ok(mut apps) => {
                                apps.sort_by_key(|a| a.host_index.unwrap_or(u32::MAX));
                                // Home shows a paired PC's app list where it has no native library,
                                // and keeps it for when the PC is away.
                                if host.record.server_certificate.is_some() && !host.native_api() {
                                    save = host.set_classic_apps(Some(
                                        crate::config::ClassicApps::of(&apps),
                                    ));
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
                    if let Some(host) = self
                        .get_mut(id)
                        .filter(|h| h.art_versions.get(&app) == Some(&version))
                    {
                        // As a cover that was never asked for: the pages ask when the PC is up.
                        if matches!(host.art.get(&app), Some(Art::Loading)) {
                            Arc::make_mut(&mut host.art).remove(&app);
                        }
                    }
                }
                Event::ArtFailed { id, app, version } => {
                    if let Some(host) = self
                        .get_mut(id)
                        .filter(|h| h.art_versions.get(&app) == Some(&version))
                    {
                        // The title for now, and the cover asked for again once the wait is over.
                        if matches!(host.art.get(&app), Some(Art::Loading)) {
                            Arc::make_mut(&mut host.art).insert(app, Art::Missing);
                            Arc::make_mut(&mut host.art_retry)
                                .insert(app, Instant::now() + ART_RETRY_INTERVAL);
                        }
                    }
                }
                Event::ArtSharper {
                    id,
                    app,
                    version,
                    image,
                    sized,
                } => {
                    let frame = self.art_frame;
                    let Some(host) = self
                        .list
                        .iter_mut()
                        .find(|h| h.id == id)
                        .filter(|h| h.art_versions.get(&app) == Some(&version))
                    else {
                        continue;
                    };
                    // Only the last read asked for lands: `art_sized` names the scale it was asked
                    // for, and none means the cover shows all of its file already. An older read
                    // landing late (behind a newer scale's, or after the cover was loaded again)
                    // would make it blurrier and stay so.
                    if let Some(sized) = sized
                        && host.art_sized.get(&app).is_none_or(|&asked| sized < asked)
                    {
                        continue;
                    }
                    // Still the cover it was loaded again for: one given up or replaced since is not.
                    if !matches!(host.art.get(&app), Some(Art::Ready(_))) {
                        continue;
                    }
                    let Some(Art::Ready(texture)) = Arc::make_mut(&mut host.art).get_mut(&app)
                    else {
                        unreachable!()
                    };
                    let old_art_id = texture.id();
                    let sharp = ctx.load_texture(
                        format!("art-{id}-{app}"),
                        image,
                        egui::TextureOptions::LINEAR,
                    );
                    crate::ambient::rebind_art(ctx, old_art_id, sharp.id());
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
                Event::AutomaticArt { id, app, image } => {
                    let shown = self.automatic.as_mut();
                    if let Some(shown) = shown.filter(|a| (a.host, a.app) == (id, app)) {
                        let linear = egui::TextureOptions::LINEAR;
                        shown.art = image.map_or(Art::Missing, |image| {
                            Art::Ready(ctx.load_texture("automatic-art", image, linear))
                        });
                    }
                }
                Event::HeroArt {
                    retry,
                    id,
                    app,
                    version,
                    image,
                    cut,
                    prepared,
                } => {
                    let frame = self.art_frame;
                    let mut landed = None;
                    if cut {
                        self.hero_cut.insert((id, app));
                    } else {
                        self.hero_cut.remove(&(id, app));
                    }
                    if let Some(host) = self
                        .get_mut(id)
                        .filter(|h| h.hero_art_versions.get(&app) == Some(&version))
                        // Given up while it was on its way.
                        .filter(|h| !matches!(h.hero_art.get(&app), Some(Art::Dropped)))
                    {
                        let art = match image {
                            Some(image) => {
                                let texture = ctx.load_texture(
                                    format!("hero-art-{id}-{app}"),
                                    image,
                                    egui::TextureOptions::LINEAR,
                                );
                                if let Some(prepared) = prepared {
                                    crate::ambient::register_prepared(ctx, texture.id(), prepared);
                                }
                                landed = Some(texture.id());
                                Art::Ready(texture)
                            }
                            None => Art::Missing,
                        };
                        if retry {
                            let at = Instant::now();
                            Arc::make_mut(&mut host.hero_art_retry).insert(
                                app,
                                if host.reach == Reach::Online {
                                    at + ART_RETRY_INTERVAL
                                } else {
                                    at
                                },
                            );
                        }
                        Arc::make_mut(&mut host.hero_art).insert(app, art);
                    }
                    if let Some(texture) = landed {
                        self.art_used.insert(texture, frame);
                        self.art_landed = true;
                    }
                }
                Event::CardArt {
                    retry,
                    id,
                    app,
                    version,
                    image,
                    cut,
                } => {
                    let frame = self.art_frame;
                    if cut {
                        self.card_cut.insert((id, app));
                    } else {
                        self.card_cut.remove(&(id, app));
                    }
                    if let Some(host) = self
                        .get_mut(id)
                        .filter(|h| h.card_art.awaits(app, &version))
                    {
                        let texture = image.map(|image| {
                            let linear = egui::TextureOptions::LINEAR;
                            ctx.load_texture(format!("card-art-{id}-{app}"), image, linear)
                        });
                        let landed = texture.as_ref().map(egui::TextureHandle::id);
                        let wait = if host.reach == Reach::Online {
                            ART_RETRY_INTERVAL
                        } else {
                            Duration::ZERO
                        };
                        let again = retry.then(|| Instant::now() + wait);
                        host.card_art.land(app, texture, again);
                        if let Some(texture) = landed {
                            self.art_used.insert(texture, frame);
                            self.art_landed = true;
                        }
                    }
                }
                Event::HeroArtAway {
                    card: true,
                    id,
                    app,
                    version,
                } => {
                    if let Some(host) = self.get_mut(id) {
                        host.card_art.away(app, &version);
                    }
                }
                Event::HeroArtFailed {
                    card: true,
                    id,
                    app,
                    version,
                } => {
                    if let Some(host) = self.get_mut(id) {
                        let again = Instant::now() + ART_RETRY_INTERVAL;
                        host.card_art.fail(app, &version, again);
                    }
                }
                Event::HeroArtAway {
                    id, app, version, ..
                } => {
                    if let Some(host) = self
                        .get_mut(id)
                        .filter(|h| h.hero_art_versions.get(&app) == Some(&version))
                        && matches!(host.hero_art.get(&app), Some(Art::Loading))
                    {
                        Arc::make_mut(&mut host.hero_art).remove(&app);
                    }
                }
                Event::HeroArtFailed {
                    id, app, version, ..
                } => {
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
                Event::StoreFacts { id, fetch, facts } => self.store_facts_landed(id, fetch, facts),
                Event::IgdbFacts { key, result } => self.igdb_facts_landed(key, result),
                Event::Art {
                    id,
                    app,
                    version,
                    image,
                    prepared,
                    sized,
                } => {
                    let frame = self.art_frame;
                    let mut landed = None;
                    // No cover never replaces one of the same version that landed first (a
                    // SteamGridDB cover for a gap the PC left).
                    let keeps = |h: &Host| {
                        image.is_none() && matches!(h.art.get(&app), Some(Art::Ready(_)))
                    };
                    if let Some(host) = self
                        .get_mut(id)
                        .filter(|h| h.art_versions.get(&app) == Some(&version) && !keeps(h))
                    {
                        let art = match image {
                            Some(image) => {
                                let texture = ctx.load_texture(
                                    format!("art-{id}-{app}"),
                                    image,
                                    egui::TextureOptions::LINEAR,
                                );
                                if let Some(prepared) = prepared {
                                    crate::ambient::register_prepared(ctx, texture.id(), prepared);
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
                Event::Native {
                    id,
                    epoch,
                    seq,
                    result,
                } => {
                    let mut reload_apps = false;
                    let mut save = false;
                    let mut wake_relay_sync = None;
                    let mut sync_hub = false;
                    let mut work_status_event = None;
                    // A reply from before an outage cannot re-enable Work or finish a newer check.
                    if let Some(host) = self.get_mut(id).filter(|h| {
                        h.native_epoch == epoch
                            && seq > h.interrupted_native_seq
                            && h.record.server_certificate.is_some()
                    }) {
                        host.native.loading = false;
                        let newest = seq > host.action_seq;
                        let mut read_work_status = None;
                        match result {
                            Ok(read) => {
                                let read = *read;
                                read_work_status = read.workstation_status;
                                host.native.error = None;
                                host.native.pairing_requests = read.pairing_requests;
                                if let Some(capabilities) = read.capabilities {
                                    host.native.work_offered = capabilities
                                        .offers_workstation_workspaces()
                                        || capabilities.offers_workstation_control();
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
                                    && (host.record.wake_macs != macs
                                        || host.record.wake_broadcasts != broadcasts)
                                {
                                    host.record.wake_macs = macs;
                                    host.record.wake_broadcasts = broadcasts;
                                    changed = true;
                                }
                                if let Some(NativeLibrary {
                                    library,
                                    last_played,
                                    playtime_minutes,
                                    collections,
                                    extra: _,
                                }) = read.library
                                {
                                    // The classic list a launch goes through follows the library.
                                    reload_apps = !host.native.library_live
                                        || host
                                            .native
                                            .library
                                            .as_ref()
                                            .is_none_or(|old| old.revision != library.revision);
                                    save = host.native.library.as_deref() != Some(&library)
                                        || host.native.last_played.as_ref() != &last_played
                                        || host.native.playtime_minutes.as_ref()
                                            != &playtime_minutes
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
                                    Err(e) => {
                                        host.native.error =
                                            Some(trf("The session could not be read. {}", &[&e]))
                                    }
                                }
                            }
                            Err(e) => {
                                host.native.pairing_requests.clear();
                                host.native.error = Some(e);
                            }
                        }
                        if host.native.error.is_some()
                            || host.reach != Reach::Online
                            || !host.paired()
                        {
                            host.native.work_offered = false;
                            host.native.work = None;
                        }
                        if !host.native.work_offered
                            || !host
                                .native
                                .capabilities
                                .as_ref()
                                .is_some_and(NativeCapabilities::offers_workstation_workspaces)
                        {
                            host.native.workspace = None;
                        }
                        // STRICT GATE: Populate `host.native.work` ONLY when the host advertises
                        // `Feature::WorkstationControl` AND `workstation_status()` succeeds.
                        let work_control_offered = host.reach == Reach::Online
                            && host.paired()
                            && host.native.work_offered
                            && host.native.error.is_none()
                            && host
                                .native
                                .capabilities
                                .as_ref()
                                .is_some_and(NativeCapabilities::offers_workstation_control)
                            && host.info.as_ref().is_some_and(|info| {
                                info.capabilities.has(Feature::WorkstationControl)
                            });
                        if !work_control_offered {
                            host.native.work = None;
                        } else {
                            match read_work_status {
                                Some(Ok(status)) => {
                                    let local_name = device_name();
                                    let extras =
                                        crate::workstation::projection::WorkExtras::default();
                                    host.native.work =
                                        crate::workstation::projection::project_if_offered(
                                            true,
                                            Some(&status),
                                            host.native.work.as_ref(),
                                            &extras,
                                            &local_name,
                                        );
                                    work_status_event = Some(Event::Workstation {
                                        id,
                                        epoch,
                                        reply: WorkstationEvent::Status(Ok(status)),
                                    });
                                }
                                Some(Err(_)) => {
                                    host.native.work = None;
                                }
                                None => {}
                            }
                        }
                    }
                    if let Some(ev) = work_status_event {
                        out.push(ev);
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
                Event::LaunchMonitors { id, epoch, result } => {
                    if let Some(host) = self
                        .get_mut(id)
                        .filter(|h| h.native_epoch == epoch && h.reach == Reach::Online)
                    {
                        host.native.launch_monitors.answered(result);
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
                event @ Event::GameUpdate { id, .. } => {
                    // The store takes a few seconds: read the library again for a while.
                    self.refresh_after_exit(id);
                    out.push(event);
                }
                Event::Wake { id, run, result } => {
                    self.poll_one(id);
                    out.push(Event::Wake { id, run, result });
                }
                event @ Event::WakeProgress { .. } => out.push(event),
                Event::WakeRelayDone {
                    id,
                    run,
                    name,
                    outcome,
                    relays,
                } => {
                    if self
                        .wake_cancel
                        .as_ref()
                        .is_some_and(|(hid, r, _)| *hid == id && *r == run)
                    {
                        self.wake_cancel = None;
                    }
                    if outcome != super::wake_relay::Outcome::Cancelled {
                        self.poll_one(id);
                    }
                    out.push(Event::WakeRelayDone {
                        id,
                        run,
                        name,
                        outcome,
                        relays,
                    });
                }
                event @ Event::Sleep { .. } => out.push(event),
                event @ Event::PcPower { .. } => out.push(event),
                Event::PairingAnswer {
                    id,
                    request,
                    name,
                    denied,
                    result,
                } => {
                    // Whatever the answer, that request is over; the device asks again with a new PIN.
                    if let Some(host) = self.get_mut(id) {
                        host.native.pairing_requests.retain(|r| r.id != request);
                    }
                    self.refresh_native(id, false);
                    out.push(Event::PairingAnswer {
                        id,
                        request,
                        name,
                        denied,
                        result,
                    });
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
                    if let (Ok(UpdateStep::Started(_)), Some(update)) = (
                        &result,
                        self.get_mut(id)
                            .and_then(|host| host.native.update.as_mut()),
                    ) {
                        update.phase = "installing".into();
                    }
                    out.push(Event::HostUpdate { id, name, result });
                }
                Event::UsbSetup { id, name, result } => {
                    // The menu says what the PC said, until the next read.
                    if let (Ok(state), Some(usb)) = (
                        &result,
                        self.get_mut(id)
                            .and_then(|host| host.native.capabilities.as_mut())
                            .and_then(|native| native.capabilities.usb.as_mut()),
                    ) {
                        usb.state = *state;
                    }
                    self.refresh_native(id, false);
                    out.push(Event::UsbSetup { id, name, result });
                }
                Event::Action { id, result } => {
                    self.refresh_after_exit(id);
                    self.load_apps(id);
                    out.push(Event::Action { id, result });
                }
                Event::HubSync {
                    id,
                    epoch,
                    seq,
                    engine,
                    cover_etags,
                    updated_covers,
                } => {
                    if !updated_covers.is_empty() {
                        if let Some(host) = self.get_mut(id).filter(|h| {
                            h.native_epoch == epoch && h.record.server_certificate.is_some()
                        }) {
                            for app_id in &updated_covers {
                                let in_snapshot =
                                    host.hub_engine.snapshot.as_ref().is_some_and(|s| {
                                        s.covers.iter().any(|c| c.app_id == *app_id)
                                    });
                                if in_snapshot && let Some(etag) = cover_etags.get(app_id) {
                                    host.hub_cover_etags.insert(*app_id, etag.clone());
                                }
                            }
                            invalidate_host_cover_textures(host, &updated_covers);
                        }
                        continue;
                    }
                    let mut resync = false;
                    let mut trigger_covers = false;
                    let mut conflict_out = None;
                    if let Some(host) = self.get_mut(id).filter(|h| h.native_epoch == epoch) {
                        host.hub_inflight = false;
                        resync = std::mem::take(&mut host.hub_resync_pending);
                        if host.hub_seq == seq && host.record.server_certificate.is_some() {
                            let conflict_appeared =
                                host.hub_engine.conflict.is_none() && engine.conflict.is_some();
                            let prev_etags = std::mem::take(&mut host.hub_cover_etags);
                            host.hub_engine = *engine;
                            host.hub_cover_etags = cover_etags;
                            if let Some(snap) = host.hub_engine.snapshot.as_ref() {
                                for (app_id, prev_etag) in prev_etags {
                                    if snap
                                        .covers
                                        .iter()
                                        .any(|c| c.app_id == app_id && c.etag == prev_etag)
                                    {
                                        host.hub_cover_etags.insert(app_id, prev_etag);
                                    }
                                }
                            }
                            host.refresh_native_hub_view();
                            trigger_covers = !resync
                                && !matches!(
                                    host.hub_engine.status,
                                    nightjar_policy::hub_sync::SyncStatus::OfflineDegraded
                                        | nightjar_policy::hub_sync::SyncStatus::PermissionDenied
                                );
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
                    } else if trigger_covers {
                        self.sync_hub_covers(id);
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
                Event::Workstation { id, epoch, reply } => {
                    let valid = self.get(id).is_some_and(|h| {
                        h.native_epoch == epoch && h.record.server_certificate.is_some()
                    });
                    if valid {
                        out.push(Event::Workstation { id, epoch, reply });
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
        if host.reach == Reach::Online
            && host.paired()
            && host.info.is_some()
            && !host.native_api()
            && matches!(host.apps, Apps::NotLoaded)
        {
            self.load_apps(id);
        }
    }

    /// Reads the PC's internet play reply while it is reached on its own network and offers
    /// it, at most every `INTERNET_READ_INTERVAL`: the device keeps it for when it is away.
    fn follow_internet_play(&mut self, id: u64) {
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let Some(host) = self.get_mut(id) else { return };
        let Some(info) = host.info.as_ref() else {
            return;
        };
        let offered = info.paired && info.capabilities.has(Feature::InternetPlay);
        let pending =
            super::internet_reply(&host.record).is_some_and(|reply| reply.networks_pending);
        let interval = if pending {
            super::INTERNET_RETRY_INTERVAL
        } else {
            INTERNET_READ_INTERVAL
        };
        let due = host.internet_read.is_none_or(|at| at.elapsed() >= interval);
        if host.reach != Reach::Online || !offered || !due || host.is_afar() {
            return;
        }
        host.internet_read = Some(Instant::now());
        let capabilities = info.capabilities.clone();
        let epoch = host.native_epoch;
        let record = host.connect_record();
        self.spawn("internet-play", move || {
            let result = client_for(&identity, &record, &record.address).and_then(|c| {
                c.internet_play(&capabilities)
                    .map(|(text, _)| text)
                    .map_err(|e| e.to_string())
            });
            Some(Event::InternetPlay {
                id,
                epoch,
                unique_id: record.unique_id.clone(),
                result,
            })
        });
    }

    fn check_foundation_probe(&mut self, id: u64) {
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let Some(host) = self.get_mut(id) else { return };
        let candidate = host.info.as_ref().is_some_and(|i| {
            !i.capabilities.has(Feature::PyroWaveBandwidthProbe)
                && crate::network_test::has_foundation_probe(i)
        });
        if host.reach != Reach::Online
            || !candidate
            || host.foundation_probe.is_some()
            || host.probing_foundation
        {
            return;
        }
        host.probing_foundation = true;
        let epoch = host.native_epoch;
        let record = host.connect_record();
        self.spawn("network-capabilities", move || {
            let found = match client_for(&identity, &record, &record.address)
                .map(|c| c.network_capabilities())
            {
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
            Some(Event::FoundationProbe {
                id,
                epoch,
                unique_id: record.unique_id,
                found,
            })
        });
    }

    #[cfg(test)]
    pub(super) fn apply_info(
        &mut self,
        id: u64,
        address: String,
        path: InfoPath,
        result: Result<Box<ServerInfo>, String>,
    ) -> bool {
        self.apply_selected_info(id, address, path, result, None)
    }

    fn apply_selected_info(
        &mut self,
        id: u64,
        address: String,
        path: InfoPath,
        result: Result<Box<ServerInfo>, String>,
        resolved: Option<(String, bool)>,
    ) -> bool {
        let mut changed = false;
        let Some(index) = self.list.iter().position(|h| h.id == id) else {
            return false;
        };
        // The user can pin a different endpoint while a poll is in flight.
        // Its old result cannot identify, merge or update the newly pinned PC.
        let accepts = |h: &Host| {
            h.record
                .pinned_address
                .as_deref()
                .is_none_or(|a| a == address)
        };
        if !accepts(&self.list[index]) {
            return false;
        }
        // A newly found address may belong to a host already listed under another one.
        if let Ok(info) = &result {
            if path == InfoPath::Pinned && info.paired {
                self.list[index].paired_poll_seq = self.list[index].info_seq;
            }
            let record = &self.list[index].record;
            let key = resolved
                .as_ref()
                .map_or_else(
                    || {
                        if record.server_id() == info.unique_id {
                            &record.unique_id
                        } else {
                            &info.unique_id
                        }
                    },
                    |(key, _)| key,
                )
                .clone();
            if let Some(certificate) = self.link_claims.get(&id)
                && !info.unique_id.is_empty()
                && self.list.iter().any(|h| {
                    h.id != id
                        && h.record.unique_id == key
                        && h.record.server_id() == info.unique_id
                        && pins_another(&h.record, certificate)
                })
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
            if let Some(other) = self.list.iter().position(|h| {
                h.id != id
                    && !h.record.unique_id.is_empty()
                    && h.record.unique_id == key
                    && h.record.server_id() == info.unique_id
                    && !colliding_certs(h, &self.list[index])
            }) {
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
                // Keep a live alias on its listed port. A verified migration
                // updates the primary and remembers the former port.
                if resolved.as_ref().is_some_and(|(_, migrate)| *migrate) {
                    let old = http_port(kept.http_port);
                    kept.http_port = http_port(dropped.http_port);
                    kept.other_http_ports.retain(|p| *p != kept.http_port);
                    if !kept.other_http_ports.contains(&old) {
                        kept.other_http_ports.push(old);
                    }
                    kept.set_primary_endpoint(&address, kept.http_port);
                }
                let own = http_port(kept.http_port);
                for port in std::iter::once(dropped.http_port)
                    .chain(dropped.other_http_ports.iter().copied())
                    .map(http_port)
                {
                    if port != own && !kept.other_http_ports.contains(&port) {
                        kept.other_http_ports.push(port);
                    }
                }
                kept.manual |= dropped.manual;
                if kept.alias.is_none() {
                    kept.alias = dropped.alias;
                }
                if kept.launch_monitor.is_none() {
                    kept.launch_monitor = dropped.launch_monitor;
                }
                if kept.pace.is_none() {
                    kept.pace = dropped.pace;
                }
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
                kept.merge_controller_maps(dropped.controller_maps);
                for (key, profile) in dropped.app_profiles {
                    kept.app_profiles.entry(key).or_insert(profile);
                }
                kept.quit_on_leave.extend(dropped.quit_on_leave);
                for a in std::iter::once(dropped.address).chain(dropped.other_addresses) {
                    if a != kept.address && !kept.other_addresses.contains(&a) {
                        kept.other_addresses.push(a);
                    }
                }
                drop_former_addresses(&mut kept.other_addresses, |_| false);
                if kept.local_endpoint.is_none() {
                    kept.local_endpoint = dropped.local_endpoint;
                }
                if kept.manual_endpoint.is_none() {
                    kept.manual_endpoint = dropped.manual_endpoint;
                }
                if kept.ipv6_endpoint.is_none() {
                    kept.ipv6_endpoint = dropped.ipv6_endpoint;
                }
                if kept.remote_address.is_none() {
                    kept.remote_address = dropped.remote_address;
                    if kept.remote_endpoint.is_none() {
                        kept.remote_endpoint = dropped.remote_endpoint;
                    }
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
                if accepts(&self.list[index]) {
                    if keep_id != id {
                        // This answer is newer than a check of the kept PC that is still out: its
                        // failure must not take the PC offline again.
                        let kept = &mut self.list[index];
                        kept.poll_seq += 1;
                        kept.info_seq = kept.poll_seq;
                        kept.polling = false;
                        kept.checking = false;
                    }
                    changed |= self.store_info(index, address, path, result);
                }
                // The sighting's poll is over with it: the kept PC is asked over pinned HTTPS now.
                if keep_id != id
                    && self
                        .get_mut(keep_id)
                        .is_some_and(|h| std::mem::take(&mut h.pinned_check))
                {
                    self.poll_one(keep_id);
                }
                return changed;
            }
            if self.list[index].record.unique_id.is_empty() && key != info.unique_id {
                self.list[index].record.set_host_key(key, &info.unique_id);
                changed = true;
            }
        }
        changed |= self.store_info(index, address, path, result);
        changed
    }

    fn store_info(
        &mut self,
        index: usize,
        address: String,
        path: InfoPath,
        result: Result<Box<ServerInfo>, String>,
    ) -> bool {
        let mut forget_uid: Option<String> = None;
        let mut clear_hub_id: Option<String> = None;
        let host = &mut self.list[index];
        if matches!(host.apps, Apps::Loading)
            && (address != host.connect_address() || result.is_err())
        {
            host.library_reads.cancel();
            host.apps = Apps::NotLoaded;
        }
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
                host.renewed = false;
                if host.networks_epoch != info.private_networks_epoch {
                    host.networks_epoch = info.private_networks_epoch;
                    host.internet_read = None;
                }
                host.reach = Reach::Online;
                host.error = None;
                host.away_advice = None;
                // The remote address answers only when none of the PC's own did: requests go
                // there for now, but the PC stays under its own, so the next poll at home finds
                // it on the LAN again rather than through the router. The same for an address that
                // holds on one network card alone.
                let remote = away_address(&host.record, &address);
                host.via_remote = ((remote || only_on_this_link(&host.record, &address))
                    && host.record.address != address
                    && host.record.pinned_address.is_none())
                .then(|| address.clone());
                if !remote {
                    // Met where it was announced, the PC announced itself. Met elsewhere, another
                    // PC may have.
                    if host.announced_left == 0 || host.announced.contains(&address) {
                        host.announced.clear();
                    } else {
                        host.announced_left -= 1;
                    }
                    changed |= move_to(&mut host.record, &address);
                }
                if host.record.server_id() != info.unique_id {
                    // Another PC answers at this address: what the old one said and allowed is not its.
                    if !host.record.unique_id.is_empty() {
                        forget_uid = Some(host.record.unique_id.clone());
                        clear_hub_id = Some(host.record.unique_id.clone());
                        host.record.notices.clear();
                        host.record.pairs_by_pake = false;
                        host.record.last_home_work = false;
                        host.record.launch_monitor = None;
                        host.record.other_http_ports.clear();
                        host.record.host_vpn_addresses.clear();
                        host.record.mac = None;
                        host.record.wake_macs.clear();
                        host.record.wake_broadcasts.clear();
                        host.record.full_chroma = Default::default();
                        host.record.sound_memory = Default::default();
                    }
                    host.native = Native::default();
                    host.reset_hub_state();
                    host.apps = Apps::NotLoaded;
                    host.set_classic_apps(None);
                    host.invalidate_identity();
                    host.foundation_probe = None;
                }
                if host.record.server_id() != info.unique_id || host.record.name != info.hostname {
                    if host.record.server_id() != info.unique_id {
                        host.record
                            .set_host_key(info.unique_id.clone(), &info.unique_id);
                    }
                    host.record.name = info.hostname.clone();
                    changed = true;
                }
                if host.record.https_port != info.https_port {
                    host.record.https_port = info.https_port;
                    changed = true;
                }
                if path == InfoPath::Pinned
                    && info.paired
                    && info.capabilities.has(Feature::PakePairing)
                {
                    changed |= !std::mem::replace(&mut host.record.pairs_by_pake, true);
                }
                if path == InfoPath::Pinned
                    && info.paired
                    && info.capabilities.has(Feature::VpnAddresses)
                    && let Some(ref vpns) = info.vpn_addresses
                    && host.record.host_vpn_addresses != *vpns
                {
                    host.record.host_vpn_addresses = vpns.clone();
                    changed = true;
                }
                changed |= nightjar_policy::wol::remember_mac(
                    &mut host.record.mac,
                    info.mac_address.as_deref(),
                );
                // The PC's own ExternalIP replaces a STUN answer (Moonlight V+ PC's NvComputer).
                if let Some(external) = info.external_ip.as_deref().and_then(public_ipv4)
                    && host.record.remote_address.as_deref() != Some(external.as_str())
                {
                    let port = http_port(host.record.http_port);
                    host.record.set_remote_endpoint(external, port);
                    changed = true;
                }
                // The host forgot this client: drop the pin so the user can pair again. Only the
                // pinned host's own word counts (its HTTPS answer, or its refusal of this client).
                if host.record.server_certificate.is_some()
                    && nightjar_policy::hosts::should_clear_cert_on_unpair(
                        info.paired || (path == InfoPath::Pinned && info.access_ended()),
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
                    host.record.internet_play = None;
                    host.record.host_vpn_addresses.clear();
                    host.apps = Apps::NotLoaded;
                    // Its grants (folders, files, USB, co-op) went with the pairing; a read in flight is dropped.
                    host.native = Native::default();
                    host.reset_hub_state();
                    host.set_classic_apps(None);
                    host.invalidate_identity();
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
                super::away::unreached(host, e, &super::wake_relay::own_subnets());
            }
        }
        let disconnected = host.reach != Reach::Online || !host.paired() || !host.native_api();
        let has_workspaces = host
            .info
            .as_ref()
            .is_some_and(|info| info.capabilities.has(Feature::WorkstationWorkspaces));
        let has_control = host
            .info
            .as_ref()
            .is_some_and(|info| info.capabilities.has(Feature::WorkstationControl));
        if disconnected || (!has_workspaces && !has_control) {
            // A PC can return before the old read finishes. Let its first new poll
            // request current permissions without waiting for the usual full-read interval.
            if host.native.work_offered || (disconnected && host.native.loading) {
                host.interrupted_native_seq = host.native_seq;
                host.native.loading = false;
                host.native.full_at = None;
            }
            host.native.work_offered = false;
        }
        if disconnected || !has_workspaces {
            host.native.workspace = None;
        }
        if disconnected {
            // Its monitors may be others when it is back.
            host.native.launch_monitors = Default::default();
        }
        if disconnected || !has_control {
            host.native.work = None;
        }
        host.sync_classic();
        if let Some(uid) = forget_uid
            && !self
                .list
                .iter()
                .any(|h| h.paired() && h.record.unique_id == uid)
        {
            self.wake_relay_keys.forget(&uid);
        }
        if let (Some(dir), Some(uid)) = (&self.store_dir, clear_hub_id) {
            super::hub_cache::clear_host_cache(dir, &uid);
        }
        changed
    }

    /// Takes in an mDNS sighting. True when a listed PC's stored address changed.
    pub(super) fn apply_discovery(
        &mut self,
        name: String,
        mut addresses: Vec<String>,
        port: u16,
    ) -> bool {
        addresses.truncate(MOST_ADDRESSES);
        self.sighted(name, addresses, port, None)
    }

    /// A PC announced itself where a listed PC was, and that one's check found the other there: the
    /// router gave the address to it, or this is another network with the same addresses. The
    /// sighting goes to the PC that answered.
    fn pass_on_sighting(&mut self, from: u64, port: u16, strangers: Vec<Stranger>) -> bool {
        let Some(Stranger { server, name, .. }) = strangers.first().cloned() else {
            return false;
        };
        let texts: Vec<String> = strangers
            .into_iter()
            .filter(|s| s.server == server)
            .map(|s| s.address)
            .collect();
        if let Some(host) = self.get_mut(from) {
            // An IPv6 address stays its PC's own. An announcement that names one of this PC's is
            // its own, and another PC still answers at the address the router has just given it.
            let own = |a: &String| {
                nightjar_policy::hosts::literal_ip(a).is_some_and(|ip| ip.is_ipv6())
                    && !texts.contains(a)
                    && (host.record.address == *a || host.record.other_addresses.contains(a))
            };
            if host.announced.iter().any(own) {
                return false;
            }
            // All of one announcement is one PC's.
            if host.announced.iter().any(|a| texts.contains(a)) {
                host.announced.clear();
            }
            // A device that gives each check another ID would keep both PCs busy without a pause.
            if host.passed_on {
                return false;
            }
        }
        self.sighted(name, texts, port, Some((from, &server)))
    }

    /// `answered`: the PC the sighting is not, and the server ID that answered there instead.
    fn sighted(
        &mut self,
        name: String,
        texts: Vec<String>,
        port: u16,
        answered: Option<(u64, &str)>,
    ) -> bool {
        let Some(first) = texts.first() else {
            return false;
        };
        self.searched_at = None;
        // A PC is an address and a port: another port on the same address is another PC (a
        // second host on that machine, or one added by hand with its own port), until it
        // answers with a listed PC's unique ID.
        let port = http_port(port);
        let at_address = |h: &Host| {
            texts.contains(&h.record.address)
                || h.record.other_addresses.iter().any(|a| texts.contains(a))
                || (h.record.unique_id.is_empty() && h.announced.iter().any(|a| texts.contains(a)))
        };
        let listed = self
            .list
            .iter()
            .enumerate()
            .filter(|(_, h)| http_port(h.record.http_port) == port)
            .filter(|(_, h)| match answered {
                None => at_address(h),
                Some((not, server)) => {
                    h.id != not
                        && (h.record.server_id() == server
                            || (h.record.unique_id.is_empty() && at_address(h)))
                }
            })
            // Several PCs can be saved under one address, after the router moved them around. The one
            // that is there now comes first, then one that never said who it is.
            .min_by_key(|(_, h)| {
                let current = texts.contains(&h.record.address);
                match h.reach {
                    Reach::Online if current && h.via_remote.is_none() => 0,
                    _ if h.record.unique_id.is_empty() => 1,
                    _ if current => 2,
                    _ => 3,
                }
            })
            .map(|(at, _)| at);
        let room = self.room_for_checks() > 0;
        if let Some(host) = listed.map(|at| &mut self.list[at]) {
            if host.record.name.is_empty() {
                host.record.name = name;
                crate::logfile::add_secrets(&host.record);
            }
            let record = &mut host.record;
            if record.pinned_address.is_none()
                && record.remote_address.as_ref() == Some(&record.address)
                && let Some(at) = record
                    .other_addresses
                    .iter()
                    .position(|a| texts.contains(a))
            {
                let promoted = record.other_addresses.remove(at);
                let port = http_port(record.http_port);
                record.set_primary_endpoint(&promoted, port);
                record.address = promoted;
                host.via_remote = None;
                return true;
            }
            // A stable IPv6 address can identify an existing card while DHCP
            // has changed its IPv4 address. Try the announcement before the
            // stale addresses, but only a verified reply can change the card.
            // A pinned PC keeps its address, but another one may be there by now.
            let hint = record
                .pinned_address
                .as_ref()
                .is_none_or(|pinned| texts.contains(pinned))
                && http_port(record.http_port) == port;
            if hint
                && host.reach == Reach::Online
                && host.via_remote.is_none()
                && texts.contains(&record.address)
                // First met at a link-local address: another one it names is the better home.
                && (!is_link_local(&record.address) || texts.iter().all(|a| is_link_local(a)))
            {
                // It answered there, so this is nearly always its own announcement. On another
                // network it can be another PC's, before this one reads as away: the next poll
                // looks who is there.
                if answered.is_none() && !record.unique_id.is_empty() && host.announced.is_empty() {
                    let address = record.address.clone();
                    host.announce(vec![address], false);
                }
            } else if hint {
                for address in &texts {
                    nightjar_core::report::redact::add_secret(address);
                }
                let fresh = if record.unique_id.is_empty() {
                    // Hold the union until identification so partial answers
                    // cannot repeatedly displace each other and restart probes.
                    let before = host.announced.len();
                    for address in texts {
                        if host.announced.len() + record.other_addresses.len() < MOST_ADDRESSES
                            && address != record.address
                            && !record.other_addresses.contains(&address)
                            && !host.announced.contains(&address)
                        {
                            host.announced.push(address);
                        }
                    }
                    before != host.announced.len()
                } else {
                    host.announce(texts, answered.is_some())
                };
                let id = host.id;
                if host.asked_poll.is_none()
                    && (room || !host.only_found())
                    && (fresh || host.last_poll.is_none_or(|t| t.elapsed() >= POLL_INTERVAL))
                {
                    self.check_lan(id);
                }
            }
            return false;
        }
        if !self.make_place(first) {
            return false;
        }
        let ipv4 = first.parse::<Ipv4Addr>().is_ok();
        let id = self.insert(HostRecord {
            name,
            address: first.clone(),
            other_addresses: texts[1..].to_vec(),
            http_port: port,
            ..Default::default()
        });
        let changed = ipv4 && self.find_remote_address(id);
        // Without room it is due as soon as there is.
        if room {
            self.poll_one(id);
        }
        changed
    }

    /// Duration until the next host in [`Hosts::due`] or [`Hosts::check_waking_lan`] is due to be
    /// polled (`Some(Duration::ZERO)` when due immediately; `None` when nothing is eligible to
    /// poll in this visibility/wake state).
    pub(crate) fn next_poll_in(
        &self,
        now: Instant,
        shown: bool,
        waking: Option<u64>,
    ) -> Option<Duration> {
        if cfg!(feature = "demo-library") || self.identity.is_none() {
            return None;
        }
        let mut earliest: Option<Duration> = None;
        // One that waits for room is asked once a check lands, which wakes the window.
        let room = self.room_for_checks() > 0;
        let may_ask = |h: &&Host| room || !h.only_found() || Some(h.id) == waking;
        for h in self.list.iter().filter(may_ask) {
            let candidate = if (shown
                || Some(h.id) == waking
                || h.recheck_until.is_some_and(|until| now < until))
                && !h.polling
                && h.background_poll.is_none()
            {
                match h.last_poll {
                    None => Some(Duration::ZERO),
                    Some(last) => {
                        let wait = h
                            .poll_interval(now)
                            .saturating_sub(now.saturating_duration_since(last));
                        if !shown
                            && Some(h.id) != waking
                            && h.recheck_until
                                .is_some_and(|until| wait >= until.saturating_duration_since(now))
                        {
                            None
                        } else {
                            Some(wait)
                        }
                    }
                }
            } else if Some(h.id) == waking
                && h.reach != Reach::Online
                && h.background_poll.is_some()
                && h.asked_poll.is_none()
            {
                Some(match h.last_poll {
                    None => Duration::ZERO,
                    Some(last) => {
                        super::POLL_INTERVAL.saturating_sub(now.saturating_duration_since(last))
                    }
                })
            } else {
                None
            };
            if let Some(wait) = candidate {
                earliest = Some(match earliest {
                    Some(best) => best.min(wait),
                    None => wait,
                });
            }
        }
        earliest
    }

    /// Takes a STUN answer as the PC's remote address. The PC's own ExternalIP, once it has
    /// answered with one, stays.
    pub(super) fn apply_remote_address(&mut self, id: u64, address: Ipv4Addr) -> bool {
        let Some(host) = self.get_mut(id) else {
            return false;
        };
        if host
            .info
            .as_ref()
            .and_then(|i| i.external_ip.as_deref())
            .and_then(public_ipv4)
            .is_some()
        {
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

/// Clears cached art textures and retries for updated cover IDs so the next paint reloads them.
fn invalidate_host_cover_textures(host: &mut Host, updated_covers: &[u32]) {
    let art = Arc::make_mut(&mut host.art);
    let hero_art = Arc::make_mut(&mut host.hero_art);
    let versions = Arc::make_mut(&mut host.art_versions);
    let hero_versions = Arc::make_mut(&mut host.hero_art_versions);
    let sized = Arc::make_mut(&mut host.art_sized);
    let retry = Arc::make_mut(&mut host.art_retry);
    let hero_retry = Arc::make_mut(&mut host.hero_art_retry);
    for app in updated_covers {
        let app = *app as i32;
        art.remove(&app);
        hero_art.remove(&app);
        versions.remove(&app);
        hero_versions.remove(&app);
        sized.remove(&app);
        retry.remove(&app);
        hero_retry.remove(&app);
        host.card_art.forget(app);
    }
}

/// Whether `address` is a link-local one of a PC that has an address for other networks as well.
fn only_on_this_link(record: &HostRecord, address: &str) -> bool {
    is_link_local(address) && !record.address.is_empty() && !is_link_local(&record.address)
}

/// Makes `address` the PC's own, keeping the old one among its others. A pinned PC keeps its
/// address: an answer from another one was still in flight when the user pinned it. A link-local
/// one only joins the others ([`only_on_this_link`]). Only the last
/// few it had stay ([`nightjar_policy::hosts::drop_former_addresses`]). True when the record changed.
pub(super) fn move_to(record: &mut HostRecord, address: &str) -> bool {
    if record.address == address || record.pinned_address.is_some() {
        return false;
    }
    if only_on_this_link(record, address) {
        if record.other_addresses.iter().any(|a| a == address) {
            return false;
        }
        record.other_addresses.push(address.to_owned());
        drop_former_addresses(&mut record.other_addresses, |_| false);
        return true;
    }
    let old = std::mem::replace(&mut record.address, address.to_owned());
    record.other_addresses.retain(|a| a != address);
    // An older build kept the remote address as the PC's own: it stays the remote one.
    if !record.other_addresses.contains(&old) && record.remote_address.as_ref() != Some(&old) {
        record.other_addresses.push(old);
        drop_former_addresses(&mut record.other_addresses, |_| false);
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
            .send(Event::Apps {
                id,
                epoch: hosts.list[0].native_epoch,
                result: Ok(vec![]),
            })
            .unwrap();
        let (events, changed, drained_any) = hosts.drain_tracked(&ctx);
        assert!(events.is_empty());
        assert!(!changed);
        assert!(drained_any, "Apps event must set drained_any");

        hosts
            .sender
            .send(Event::FoundationProbe {
                id,
                epoch: hosts.list[0].native_epoch,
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

    /// The Control Center's second-PC form reads the PCs' answers while a stream plays: the end of
    /// a quit the launcher asked for must still reach the launcher.
    #[test]
    fn what_a_stream_does_not_want_waits_for_the_launcher() {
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
        let quit = |hosts: &Hosts| {
            hosts
                .sender
                .send(Event::Quit { id, result: Ok(()) })
                .unwrap();
        };
        quit(&hosts);
        let (taken, news) = hosts.drain_behind_stream(&ctx, |_| false);
        assert!(taken.is_empty() && news);
        let (taken, news) = hosts.drain_behind_stream(&ctx, |_| false);
        assert!(taken.is_empty() && !news, "an answer is news once");
        // A side that starts waits for its own quit, and takes only what came for it.
        quit(&hosts);
        let (taken, _) = hosts.drain_behind_stream(&ctx, |e| matches!(e, Event::Quit { .. }));
        assert_eq!(taken.len(), 1);
        hosts.kept.1 = true;
        let (events, changed, drained_any) = hosts.drain_tracked(&ctx);
        assert!(matches!(events[..], [Event::Quit { id: of, .. }] if of == id));
        assert!(changed && drained_any, "the stored hosts are saved now");
        let (events, changed, drained_any) = hosts.drain_tracked(&ctx);
        assert!(events.is_empty() && !changed && !drained_any);
    }

    #[test]
    fn next_poll_in_returns_none_when_minimized_idle_and_honors_recheck_or_waking() {
        let mut hosts = Hosts::without_discovery(
            vec![HostRecord {
                unique_id: "uid-poll".into(),
                name: "TestPC".into(),
                address: "127.0.0.1".into(),
                http_port: 47989,
                ..Default::default()
            }],
            Arc::new(|| {}),
        );
        // Without identity, never schedules polls.
        let now = Instant::now();
        assert_eq!(hosts.next_poll_in(now, true, None), None);

        hosts.identity = Some(Arc::new(
            nightjar_core::http::ClientIdentity::generate().unwrap(),
        ));
        let id = hosts.list[0].id;
        hosts.list[0].last_poll = Some(now);

        // Minimized/hidden with no waking host and no active recheck window -> None (no 250 ms timer).
        assert_eq!(hosts.next_poll_in(now, false, None), None);
        // Visible window -> POLL_INTERVAL remaining.
        assert_eq!(
            hosts.next_poll_in(now, true, None),
            Some(super::POLL_INTERVAL)
        );
        // Hidden while waking that host -> POLL_INTERVAL remaining.
        assert_eq!(
            hosts.next_poll_in(now, false, Some(id)),
            Some(super::POLL_INTERVAL)
        );
        // Hidden with active post-exit recheck window -> RECHECK_INTERVAL remaining.
        hosts.list[0].recheck_until = Some(now + Duration::from_secs(5));
        assert_eq!(
            hosts.next_poll_in(now, false, None),
            Some(super::RECHECK_INTERVAL)
        );
    }

    #[test]
    fn hub_sync_cover_batch_preserves_inflight_and_etags_and_invalidates_updated_art() {
        use nightjar_core::http::native_api::hub::{CoverEntry, HubSnapshot};
        use nightjar_policy::hub_sync::SyncEngine;
        use std::collections::BTreeMap;

        let cover = |app_id: u32, etag: &str| CoverEntry {
            app_id,
            app_uuid: format!("app-{app_id}"),
            etag: etag.into(),
            bytes: 128,
            width: 600,
            height: 900,
            mime: "image/png".into(),
            updated_unix_ms: 0,
        };

        let ctx = egui::Context::default();
        let mut record = HostRecord {
            unique_id: "uid-covers".into(),
            name: "TestPC".into(),
            address: "127.0.0.1".into(),
            http_port: 47989,
            ..Default::default()
        };
        record.server_certificate =
            Some("-----BEGIN CERTIFICATE-----\nAA==\n-----END CERTIFICATE-----\n".into());
        let mut hosts = Hosts::without_discovery(vec![record], Arc::new(|| {}));
        let id = hosts.list[0].id;
        let epoch = hosts.list[0].native_epoch;
        let snap = HubSnapshot {
            snapshot_revision: 3,
            covers: vec![cover(10, "sha256:new10"), cover(20, "sha256:keep20")],
            ..Default::default()
        };
        let mut engine = SyncEngine::default();
        engine.apply_snapshot_200(snap, Some("\"rev:3\"".into()));
        hosts.list[0].hub_engine = engine.clone();
        hosts.list[0].hub_inflight = true;
        hosts.list[0]
            .hub_cover_etags
            .insert(20, "sha256:keep20".into());
        Arc::make_mut(&mut hosts.list[0].art_retry).insert(10, Instant::now());
        Arc::make_mut(&mut hosts.list[0].art_retry).insert(20, Instant::now());

        // Async cover-worker batch (`updated_covers = [10]`) arrives while `hub_inflight == true`.
        let mut batch_etags = BTreeMap::new();
        batch_etags.insert(10, "sha256:new10".into());
        batch_etags.insert(99, "sha256:not-in-snap".into());
        hosts
            .sender
            .send(Event::HubSync {
                id,
                epoch,
                seq: 999, // cover worker leaves hub_seq check untouched
                engine: Box::new(SyncEngine::default()),
                cover_etags: batch_etags,
                updated_covers: vec![10],
            })
            .unwrap();
        let _ = hosts.drain_tracked(&ctx);

        let h = &hosts.list[0];
        assert!(
            h.hub_inflight,
            "cover batch must not clear main sync hub_inflight"
        );
        assert_eq!(
            h.hub_cover_etags.get(&10).map(String::as_str),
            Some("sha256:new10")
        );
        assert!(
            !h.hub_cover_etags.contains_key(&99),
            "apps outside snapshot must not be inserted"
        );
        assert!(
            !h.art_retry.contains_key(&10),
            "updated cover 10 invalidated"
        );
        assert!(h.art_retry.contains_key(&20), "untouched cover 20 retained");

        // Later main sync_hub_cycle completion (`updated_covers = []`) must preserve concurrently
        // completed app 10 ETag while picking up snapshot changes.
        let mut cycle_etags = BTreeMap::new();
        cycle_etags.insert(20, "sha256:keep20".into());
        hosts
            .sender
            .send(Event::HubSync {
                id,
                epoch,
                seq: h.hub_seq,
                engine: Box::new(engine),
                cover_etags: cycle_etags,
                updated_covers: Vec::new(),
            })
            .unwrap();
        let _ = hosts.drain_tracked(&ctx);
        let h = &hosts.list[0];
        assert!(!h.hub_inflight);
        assert_eq!(
            h.hub_cover_etags.get(&10).map(String::as_str),
            Some("sha256:new10")
        );
        assert_eq!(
            h.hub_cover_etags.get(&20).map(String::as_str),
            Some("sha256:keep20")
        );
    }
}
