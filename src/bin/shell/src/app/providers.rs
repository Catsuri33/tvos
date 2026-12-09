//! Questions to apps that offer the system something (their manifest's
//! `provides`): where a channel plays, a lineup to publish again (decision
//! 0034), what they have for a search (decision 0047). An app that doesn't
//! run is started for them *without a screen*, and stopped once it has
//! nothing left to answer.

use super::*;
use crate::apps::process::Running;
use tvos_ipc::app::AppRequest;

/// A provider has this long to say where a channel plays.
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(10);
/// And this long to publish again.
const REFRESH_TIMEOUT: Duration = Duration::from_secs(60);

/// A question to a provider, waiting for its answer.
struct Call {
    id: u32,
    provider: String,
    kind: CallKind,
    deadline: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum CallKind {
    /// For tune number `tune` of the session, or of the preview.
    Resolve {
        tune: u64,
        preview: bool,
    },
    Refresh,
    /// For query number `query` of the search.
    Search {
        query: u64,
    },
}

#[derive(Default)]
pub(super) struct Providers {
    /// Runs started without a screen, for `calls`.
    pub(super) background: Vec<Running>,
    calls: Vec<Call>,
    next_call: u32,
}

impl Providers {
    /// Who is being asked something `kind` accepts.
    pub(super) fn asked(&self, kind: impl Fn(CallKind) -> bool) -> Vec<String> {
        self.calls
            .iter()
            .filter(|c| kind(c.kind))
            .map(|c| c.provider.clone())
            .collect()
    }

    /// Questions nobody waits for any more: their answers are dropped.
    pub(super) fn forget(&mut self, kind: impl Fn(CallKind) -> bool) {
        self.calls.retain(|c| !kind(c.kind));
    }

    /// When the next question runs out of time.
    pub(super) fn next_deadline(&self) -> Option<Instant> {
        self.calls.iter().map(|c| c.deadline).min()
    }
}

impl Shell {
    /// The run of app `id` that can be asked something: on screen or
    /// under it, else one without a screen.
    fn provider_run(&self, id: &str) -> Option<&Running> {
        self.apps
            .running
            .iter()
            .chain(self.providers.background.iter())
            .find(|r| r.id == id && !r.stopping)
    }

    /// Ask provider `id` something (`event` gets the call's id); it is
    /// started without a screen if it doesn't run. False if it can't be.
    pub(super) fn call_provider(
        &mut self,
        id: &str,
        kind: CallKind,
        event: impl FnOnce(u32) -> AppEvent,
    ) -> bool {
        let Some(entry) = self
            .apps
            .registry
            .get(id)
            .filter(|a| match kind {
                CallKind::Search { .. } => a.manifest.search(),
                CallKind::Resolve { .. } | CallKind::Refresh => a.manifest.live_tv(),
            })
            .cloned()
        else {
            log::warn!("providers: {id} doesn't provide this ({kind:?})");
            return false;
        };
        if self.provider_run(id).is_none() {
            let start = self.app_start(id);
            match Running::spawn(&entry, start, crate::service_sink()) {
                Ok(r) => {
                    log::info!("providers: {id} started without a screen");
                    self.providers.background.push(r);
                }
                Err(e) => {
                    log::error!("providers: can't start {id}: {e}");
                    return false;
                }
            }
        }
        let p = &mut self.providers;
        p.next_call = p.next_call.wrapping_add(1).max(1);
        let call = p.next_call;
        if let Some(r) = self.provider_run(id) {
            r.send(&event(call));
        }
        let timeout = match kind {
            CallKind::Resolve { .. } => RESOLVE_TIMEOUT,
            CallKind::Refresh => REFRESH_TIMEOUT,
            CallKind::Search { .. } => self.search.timeout(),
        };
        self.providers.calls.push(Call {
            id: call,
            provider: id.into(),
            kind,
            deadline: Instant::now() + timeout,
        });
        true
    }

    /// Runs without a screen that have nothing left to answer stop. Those
    /// that answer the search are kept while it is on screen: the viewer
    /// types on.
    pub(super) fn stop_idle_background(&mut self) {
        let searching = self.nav.screen == Screen::Search;
        let calls = &self.providers.calls;
        let timeout = self.apps.stop_timeout;
        for r in self.providers.background.iter_mut() {
            let kept = searching
                && self
                    .apps
                    .registry
                    .get(&r.id)
                    .is_some_and(|a| a.manifest.search());
            if !r.stopping && !kept && !calls.iter().any(|c| c.provider == r.id) {
                log::info!("providers: {} has nothing left to answer: stopped", r.id);
                r.stop(timeout);
            }
        }
    }

    /// A provider answered.
    pub(super) fn provider_answer(&mut self, provider: &str, req: AppRequest) {
        let id = match &req {
            AppRequest::ChannelResolved { id, .. }
            | AppRequest::LineupRefreshed { id, .. }
            | AppRequest::SearchResults { id, .. } => *id,
            _ => return,
        };
        let Some(k) = self
            .providers
            .calls
            .iter()
            .position(|c| c.id == id && c.provider == provider)
        else {
            log::info!("providers: {provider} answered {id}, which nobody waits for");
            return;
        };
        let call = self.providers.calls.remove(k);
        match (call.kind, req) {
            (
                CallKind::Resolve { tune, preview },
                AppRequest::ChannelResolved { stream, error, .. },
            ) => {
                let r = stream.ok_or_else(|| {
                    error.unwrap_or_else(|| "The channel's app gave no stream".into())
                });
                self.channel_resolved(tune, preview, r);
            }
            (CallKind::Refresh, AppRequest::LineupRefreshed { error, .. }) => {
                if let Some(e) = error {
                    log::warn!("live: {provider} couldn't publish again: {e}");
                }
                self.next_refresh();
            }
            (CallKind::Search { query }, AppRequest::SearchResults { items, error, .. }) => {
                let r = match error {
                    Some(e) => Err(e),
                    None => Ok(items),
                };
                self.search_answered(provider, query, r);
            }
            (kind, _) => {
                log::warn!("providers: {provider} answered {id} ({kind:?}) with another kind")
            }
        }
        self.stop_idle_background();
        self.system_news();
    }

    /// A question that won't be answered: `what` happened to its app.
    fn call_failed(&mut self, c: Call, what: &str) {
        match c.kind {
            CallKind::Resolve { tune, preview } => {
                self.channel_resolved(tune, preview, Err(format!("The channel's app {what}")))
            }
            CallKind::Refresh => self.next_refresh(),
            CallKind::Search { query } => {
                self.search_answered(&c.provider, query, Err(what.into()))
            }
        }
    }

    /// Questions not answered in time. Whether there were any.
    pub(super) fn providers_tick(&mut self, now: Instant) -> bool {
        let (late, keep): (Vec<Call>, Vec<Call>) = std::mem::take(&mut self.providers.calls)
            .into_iter()
            .partition(|c| now >= c.deadline);
        self.providers.calls = keep;
        if late.is_empty() {
            return false;
        }
        for c in late {
            log::warn!(
                "providers: {} didn't answer {:?} in time",
                c.provider,
                c.kind
            );
            self.call_failed(c, "didn't answer");
        }
        self.stop_idle_background();
        self.system_news();
        true
    }

    /// Run `generation` ended: if it was one without a screen, its calls
    /// fail. Whether it was.
    pub(super) fn background_exited(&mut self, generation: u64, ok: bool, how: &str) -> bool {
        let Some(k) = self
            .providers
            .background
            .iter()
            .position(|r| r.generation == generation)
        else {
            return false;
        };
        let r = self.providers.background.remove(k);
        if !ok {
            log::warn!("providers: {} stopped unexpectedly ({how})", r.id);
        }
        // Another run of it may still answer.
        if self.provider_run(&r.id).is_none() {
            let (gone, keep): (Vec<Call>, Vec<Call>) = std::mem::take(&mut self.providers.calls)
                .into_iter()
                .partition(|c| c.provider == r.id);
            self.providers.calls = keep;
            for c in gone {
                self.call_failed(c, "stopped");
            }
        }
        self.system_news();
        true
    }

    /// A run without a screen of app `id`, now wanted on screen: it is
    /// the one shown (it has started already).
    pub(super) fn take_background(&mut self, id: &str) -> Option<Running> {
        let k = self
            .providers
            .background
            .iter()
            .position(|r| r.id == id && !r.stopping)?;
        Some(self.providers.background.remove(k))
    }
}
