//! The event loop: tasks, timers, rendering updates and what a settled page waits for.

use super::*;

/// Tasks between checks for answers on their way.
pub(super) const POLL_EVERY: usize = 16;

/// How long the page waits for a request still on its way before it is ready without it, in
/// ms. The settle window bounds the page's timers, not its network: content a script or a
/// `fetch()` loads in that time still arrives (a straggler is listed, not waited for).
pub(super) const STRAGGLER_MS: f64 = 5000.0;

pub(super) fn run_timer(cx: &mut Cx<'_, '_, '_>, t: &Timer) {
    let f = cx.local(&t.cb);
    if f.is_undefined() {
        crate::dom::animations::fire(cx, t.id);
    } else if f.is_function() {
        // A timer runs in the world that set it (`this` is that world's window).
        let world = cx.world_of(&t.cb);
        cx.in_world(world, |cx| {
            let global = cx.scope.get_current_context().global(cx.scope);
            let args: Vec<v8::Local<v8::Value>> = if t.idle {
                let d = crate::dom::platform::idle_deadline(cx);
                vec![cx.wrap(d).into()]
            } else if t.frame {
                let now = {
                    let sh = cx.realm.shared.borrow();
                    sh.now - cx.realm.origin.get()
                };
                vec![v8::Number::new(cx.scope, now).into()]
            } else {
                t.args.iter().map(|a| cx.local(a)).collect()
            };
            let _ = cx.invoke(&t.cb, global.into(), &args);
        });
    } else if f.is_string() {
        // `setTimeout("code", …)`: compile and run as a script.
        let code = cv::string(cx, f).unwrap_or_default();
        let scope = &mut *cx.scope;
        v8::tc_scope!(let tc, scope);
        if let Some(src) = v8::String::new(tc, &code) {
            let ok = v8::Script::compile(tc, src, None)
                .and_then(|s| s.run(tc))
                .is_some();
            if !ok
                && !tc.is_execution_terminating()
                && let Some(ex) = tc.exception()
            {
                let msg = tc.message();
                let err = page_error(tc, ex, msg);
                cx.realm.shared.borrow_mut().push_error(err);
            }
        }
    }
}

/// Notifies mutation observers until no callback queues more records (bounded), with a
/// microtask checkpoint after each round.
pub(super) fn notify_observers(cx: &mut Cx<'_, '_, '_>) {
    notify(cx, false);
}

/// Rendering updates past the deadline of a step, at most: one that a callback causes is seen,
/// a page that asks for one in each frame does not hold the step.
const MAX_LATE: u32 = 3;

/// [`notify_observers`]; `render_now`: also the rendering update left for the frame's end.
pub(super) fn notify(cx: &mut Cx<'_, '_, '_>, render_now: bool) {
    crate::dom::sheets::sync(cx);
    if !render_now {
        crate::dom::intersection::defer_others(cx);
    }
    let render = crate::dom::intersection::rendering(cx, render_now);
    // This frame's rendering update: what the rest of the frame asks for is left due.
    if render {
        crate::dom::intersection::rendered(cx);
    }
    let mut looked = false;
    let mut resize_pass = 0;
    for _ in 0..100 {
        let mutations = crate::dom::observers::deliver(cx);
        let slots = crate::dom::shadow::deliver_slotchange(cx);
        if render {
            cx.realm.measure_frames(false);
        }
        if render {
            crate::dom::autofocus::deliver(cx);
        }
        let window = crate::frames::deliver_resize(cx);
        let scrolled = crate::dom::scroll::deliver(cx);
        let media = crate::dom::platform::deliver_media(cx);
        crate::dom::animations::deliver(cx, render);
        let resized = crate::dom::platform::deliver_resize(cx, resize_pass, render);
        let timed = crate::dom::timing::deliver(cx);
        let frames = crate::frames::deliver_blank_frames(cx);
        let errors = crate::dom::deliver_page_errors(cx);
        let refused = crate::policy::deliver(cx);
        let selected = crate::dom::selecting::deliver(cx);
        if matches!(resized, Ok(true)) {
            resize_pass += 1;
        }
        let moved = render
            && matches!(
                crate::dom::html_or_svg_or_math_ml_element::fix_focus(cx),
                Ok(true)
            );
        let ran = matches!(mutations, Ok(true))
            || moved
            || matches!(slots, Ok(true))
            || matches!(scrolled, Ok(true))
            || matches!(media, Ok(true))
            || matches!(timed, Ok(true))
            || matches!(errors, Ok(true))
            || frames
            || window
            || refused
            || matches!(selected, Ok(true))
            || matches!(resized, Ok(true));
        // Last in HTML's rendering update, once: an observer that a callback makes hears of
        // its targets in the next frame.
        let ran = ran || {
            let first = !std::mem::replace(&mut looked, true);
            matches!(
                crate::dom::intersection::deliver(cx, render && first),
                Ok(true)
            )
        };
        if !ran || cx.scope.is_execution_terminating() {
            break;
        }
        cx.scope.perform_microtask_checkpoint();
    }
}

impl Engine {
    /// Runs the event loop on the virtual clock until nothing is due within `window_ms`, or the
    /// task limit is reached: timers due now, then script requests in issue order (sent
    /// through the session's network state and `env`, outside any task, so network time never
    /// counts against a task's time limit), then the next timer.
    ///
    /// Realtime opens, frames and closes run in request order. Each incoming
    /// message becomes a task when no other work is due. After a send, the
    /// engine waits up to one second for a first reply. Replay skips the wait.
    pub fn settle(&mut self, window_ms: f64, env: &dyn pageon_env::Env) -> Settled {
        crate::within(env, || self.settle_within(window_ms, env))
    }

    fn settle_within(&mut self, window_ms: f64, env: &dyn pageon_env::Env) -> Settled {
        let start = self.shared.borrow().now;
        if let Some(frames) = self.frame_tree() {
            let resized: Vec<_> = self
                .resized_from_outside(&frames.borrow())
                .cloned()
                .collect();
            for r in resized {
                r.fit_window();
                self.shared.borrow_mut().render_due.insert(r.id);
            }
        }
        let mut s = self.run_loop(window_ms, env);
        if self.held() {
            s.virtual_ms = (self.shared.borrow().now - start).max(0.0) as u64;
            return s;
        }
        // The frames' last sizes, and what their documents do about them.
        if self.measure_frames() && !self.exhausted() {
            let left = (start + window_ms - self.shared.borrow().now).max(0.0);
            let more = self.run_loop(left, env);
            s.tasks += more.tasks;
            s.pending = more.pending;
            s.pending_requests = more.pending_requests;
        }
        if self.imports_wanted() && !self.exhausted() {
            let left = (start + window_ms - self.shared.borrow().now).max(0.0);
            let more = self.run_loop(left, env);
            s.tasks += more.tasks;
            s.pending = more.pending;
            s.pending_requests = more.pending_requests;
        }
        let mut hidden = false;
        let changed: Vec<usize> = self
            .realms
            .iter()
            .filter(|(_, r)| {
                let st = r.st.borrow();
                st.focus_seen != st.mutations && r.dom.borrow().focused().is_some()
            })
            .map(|(_, r)| r.id)
            .collect();
        for realm in changed {
            hidden |= self
                .with_cx(realm, |cx| {
                    crate::dom::html_or_svg_or_math_ml_element::look_at_focus(cx)
                })
                .unwrap_or(false);
        }
        if hidden && !self.exhausted() {
            let left = (start + window_ms - self.shared.borrow().now).max(0.0);
            let more = self.run_loop(left, env);
            s.tasks += more.tasks;
            s.pending = more.pending;
            s.pending_requests = more.pending_requests;
        }
        let reply = {
            let mut sh = self.shared.borrow_mut();
            std::mem::take(&mut sh.streams.sent) && !sh.streams.open.is_empty()
        };
        if reply && !self.exhausted() {
            let n = self.stream_poll(env, crate::dom::realtime::REPLY_WAIT_MS);
            if n > 0 {
                let left = (start + window_ms - self.shared.borrow().now).max(0.0);
                let more = self.run_loop(left, env);
                s.tasks += n + more.tasks;
                s.pending = more.pending;
                s.pending_requests = more.pending_requests;
            }
            self.shared.borrow_mut().streams.sent = false;
        }
        s.virtual_ms = (self.shared.borrow().now - start).max(0.0) as u64;
        // What the page is read without: each once.
        let late = self.on_the_way(|url, _| url.to_owned());
        let mut sh = self.shared.borrow_mut();
        for url in late {
            if sh.stragglers.insert(url.clone()) {
                sh.error(
                    PageErrorKind::Load,
                    format!(
                        "{} after {} s; the page is read without it for now",
                        crate::LATE,
                        STRAGGLER_MS / 1000.0
                    ),
                    url,
                );
            }
        }
        drop(sh);
        s
    }

    /// Restyles the documents whose stylesheets changed, as the next view would; whether they
    /// name sheets by `@import` that are not loaded yet.
    pub(super) fn imports_wanted(&self) -> bool {
        for (_, r) in &self.realms {
            let changed = r.dom.try_borrow().is_ok_and(|d| d.sheets_changed());
            if changed {
                let _ = r.sync_styles();
            }
        }
        !self.shared.borrow().scripts.is_empty()
    }

    /// Finishes the WebAssembly modules being compiled (`WebAssembly.compile`): V8 does that in
    /// tasks of its platform, which has no thread but this one. Whether there were any.
    pub(super) fn finish_wasm(&mut self) -> bool {
        self.isolate.lock().has_pending_background_tasks()
            && self.platform_tasks("wasm", |i| i.has_pending_background_tasks())
    }

    /// Runs tasks of V8's platform while there are any and `more` says so. Whether any ran.
    fn platform_tasks(&mut self, what: &str, more: fn(&v8::Isolate) -> bool) -> bool {
        let (ran, fired) = self.guarded(|e| {
            let platform = v8::V8::get_current_platform();
            let mut isolate = e.isolate.lock();
            let mut ran = false;
            while more(&isolate) && v8::Platform::pump_message_loop(&platform, &isolate, false) {
                ran = true;
            }
            isolate.perform_microtask_checkpoint();
            ran
        });
        report_rejections(&self.shared);
        self.terminated(fired, what);
        ran
    }

    pub(super) fn run_loop(&mut self, window_ms: f64, env: &dyn pageon_env::Env) -> Settled {
        let start = self.shared.borrow().now;
        let deadline = start + window_ms;
        let mut tasks = 0;
        let mut late = 0;
        // Answers are collected every few tasks (each check may cross to the broker), and
        // whenever the page has nothing else to do.
        let mut next_poll = 0;
        while tasks < self.limits.tasks && !self.exhausted() && pageon_env::turns::go_on() {
            if tasks >= next_poll {
                next_poll = tasks + POLL_EVERY;
                if self.in_flight() > 0 {
                    self.arrivals(env, 0);
                }
            }
            // Inserted scripts and dynamic imports run before any other task.
            let ran = self.run_scripts(env);
            if ran > 0 {
                tasks += ran;
                continue;
            }
            self.reclaim();
            if self.finish_wasm() {
                tasks += 1;
                continue;
            }
            // Requests leave as soon as the task that made them is over; their answers are tasks.
            while let Some(p) = {
                let mut sh = self.shared.borrow_mut();
                sh.requests.pop_front()
            } {
                self.send(p, env);
            }
            self.collect_mail();
            if !self.shared.borrow().cookie_watch.is_empty()
                && let Some(net) = self.net()
            {
                let count = net.borrow().cookie_changes();
                crate::dom::services::cookies_moved(&self.shared, count);
            }
            // Messages and timers run in one order: by when they are due, then as they came.
            let (due_now, next) = {
                let sh = self.shared.borrow();
                (sh.task_due(), sh.next_task())
            };
            if due_now && let Some((key, true)) = next {
                tasks += 1;
                self.mail(key);
                continue;
            }
            // Passkey calls, answered by the environment (the broker in a sandbox).
            let call = self.shared.borrow_mut().passkey_calls.pop_front();
            if let Some(w) = call {
                tasks += 1;
                let reply = env.passkey(&w.call);
                let realm = w.realm;
                let (_, fired) = self.guarded(|e| {
                    e.with_cx(realm, |cx| crate::dom::credentials::answer(cx, w, reply));
                });
                self.terminated(fired, "passkey");
                continue;
            }
            if !due_now {
                let op = self.shared.borrow_mut().streams.ops.pop_front();
                if let Some(op) = op {
                    tasks += 1;
                    self.stream_op(op, env);
                    continue;
                }
                if !self.shared.borrow().streams.open.is_empty() {
                    let n = self.stream_poll(env, 0);
                    if n > 0 {
                        tasks += n;
                        continue;
                    }
                }
            }
            // A frame loads, and another engine gets its messages, before the clock moves on:
            // the page sees to it and comes back.
            if !due_now && self.held() {
                break;
            }
            // Intersection updates left for the frame's end: due once the next timer is in a
            // later frame, or nothing else is due.
            if self.render(deadline, &mut late) {
                tasks += 1;
                continue;
            }
            // Nothing to do but wait for answers: wait for real, up to the next timer, and the
            // page's clock moves on as long (a slow answer cannot freeze the page's timers).
            // Past the window, only requests younger than `STRAGGLER_MS` are waited for. The
            // requests of the page's other engines count too: the time they take passes here.
            if self.take_answers() {
                continue;
            }
            let own = self.on_the_way(|_, since| since as f64).into_iter();
            // Their clocks are others: at most from when this loop began.
            let others = self.others_since().map(|since| since.min(start));
            let latest = own.chain(others).reduce(f64::max).map(|t| t + STRAGGLER_MS);
            if let Some(stragglers) = latest {
                let now = self.shared.borrow().now;
                let next = self.shared.borrow().next_task();
                let until = next
                    .map(|(k, mail)| (k.0 as f64 / 1000.0, mail))
                    .filter(|(d, mail)| *mail || *d <= deadline)
                    .map_or(stragglers, |(d, _)| d.min(stragglers));
                if until > now {
                    // To the millisecond the clock then shows, and not past it: a recording
                    // tells by it whether an answer came in this wait or after it.
                    let wait = until as u64 - now as u64;
                    let (waited, came) = self.arrivals(env, wait);
                    self.look(waited as f64);
                    let mut sh = self.shared.borrow_mut();
                    // Whole milliseconds, as a recording keeps them.
                    sh.now = if came {
                        now + waited.min(wait) as f64
                    } else {
                        until
                    };
                    continue;
                }
            }
            if self.unanswered() {
                continue;
            }
            let ahead = {
                let sh = self.shared.borrow();
                sh.next_task()
                    .map(|(key, _)| key.0 as f64 / 1000.0)
                    .filter(|due| *due <= deadline)
                    .map(|due| due - sh.now)
            };
            if let Some(ms) = ahead {
                self.look(ms);
            }
            let next = {
                let mut sh = self.shared.borrow_mut();
                let Some((key, mail)) = sh.next_task() else {
                    break;
                };
                let due = key.0 as f64 / 1000.0;
                // An answer that is here runs in this window, whenever it is due. That a retry
                // failed again is left for the next step: the page would only try once more.
                let again =
                    matches!(sh.mail.get(&key), Some(crate::realm::Mail::Answer(p)) if p.again);
                if due > deadline && (!mail || again) {
                    break;
                }
                sh.now = sh.now.max(due.min(deadline));
                if mail {
                    drop(sh);
                    tasks += 1;
                    self.mail(key);
                    continue;
                }
                key
            };
            tasks += 1;
            self.timer(next);
        }
        let inflight = self.wanted();
        let sh = self.shared.borrow();
        Settled {
            tasks,
            pending: sh.timers.len() + sh.mail.len() - sh.answers(),
            pending_requests: sh.requests.len() + sh.answers() + inflight,
            virtual_ms: (sh.now - start).max(0.0) as u64,
        }
    }

    /// Runs the timer `key`.
    pub(crate) fn timer(&mut self, key: crate::realm::Due) {
        let Some(mut timer) = self.shared.borrow_mut().timers.remove(&key) else {
            return;
        };
        let realm = timer.realm;
        if let Some(w) = self.watch.as_mut() {
            w.others |= !timer.caused;
        }
        timer.nesting = (timer.nesting + 1).min(crate::realm::MAX_NESTING);
        {
            let mut sh = self.shared.borrow_mut();
            sh.uncaused = !timer.caused;
            sh.nesting = timer.nesting;
        }
        let (_, fired) = self.guarded(|e| {
            e.with_cx(realm, |cx| run_timer(cx, &timer));
        });
        {
            let mut sh = self.shared.borrow_mut();
            sh.uncaused = false;
            sh.nesting = 0;
        }
        self.terminated(fired, "timer");
        self.shared.borrow_mut().tag_errors(realm);
        if let Some(every) = timer.interval {
            let mut sh = self.shared.borrow_mut();
            if !fired && !sh.cancelled.contains(&timer.id) {
                // Rescheduling keeps the same callback; the timer is moved, not cloned
                // (cloning a handle needs the isolate's lock).
                let least = if timer.nesting >= crate::realm::MAX_NESTING {
                    4.0
                } else {
                    1.0
                };
                sh.schedule(timer, every.max(least));
            }
        }
    }

    /// Makes the rendering updates left for the end of the current frame once nothing else is
    /// due in it: the clock moves to the next frame (when within `deadline`), as a browser
    /// renders at its next frame. Whether any ran. `late`: updates made past the deadline.
    pub(super) fn render(&mut self, deadline: f64, late: &mut u32) -> bool {
        let due: Vec<usize> = {
            let mut sh = self.shared.borrow_mut();
            if sh.render_due.is_empty() {
                return false;
            }
            let frame = sh.frame_at(sh.now);
            let this_frame = sh
                .next_task()
                .is_some_and(|(k, _)| sh.frame_at(k.0 as f64 / 1000.0) <= frame);
            let next = sh.frame_start(frame + 1);
            if this_frame {
                return false;
            }
            // Past the deadline the update still runs (observers fire before the loop
            // returns), without moving the clock beyond it. What goes on frame after frame
            // is left for the next step.
            if next <= deadline {
                sh.now = sh.now.max(next);
            } else if *late < MAX_LATE {
                *late += 1;
            } else {
                return false;
            }
            std::mem::take(&mut sh.render_due).into_iter().collect()
        };
        for realm in due {
            let (_, fired) = self.guarded(|e| {
                e.with_cx(realm, |cx| notify(cx, true));
            });
            self.terminated(fired, "intersection");
        }
        true
    }

    /// Lets `ms` of virtual time pass, running what falls due.
    ///
    /// A page that has something to do first ([`Engine::held`]) ends the wait early ([`Settled::virtual_ms`] says how much
    /// passed).
    ///
    /// While the page holds realtime connections, real time passes too: up to `ms`, until a
    /// first message arrives (none in a replay, where messages come at their recorded times).
    pub fn wait(&mut self, ms: u64, env: &dyn pageon_env::Env) -> Settled {
        self.pass(ms, ms, env)
    }

    /// The same for `ms` that passed already: takes the messages that came meanwhile, and waits
    /// for none.
    pub fn go_on(&mut self, ms: u64, env: &dyn pageon_env::Env) -> Settled {
        self.pass(ms, 0, env)
    }

    fn pass(&mut self, ms: u64, real: u64, env: &dyn pageon_env::Env) -> Settled {
        let target = self.shared.borrow().now + ms as f64;
        let mut s = self.settle(ms as f64, env);
        if self.held() {
            return s;
        }
        if !self.shared.borrow().streams.open.is_empty() && !self.exhausted() {
            let n = self.stream_poll(env, real);
            if n > 0 {
                let left = (target - self.shared.borrow().now).max(0.0);
                let more = self.settle(left, env);
                s.tasks += n + more.tasks;
            }
        }
        let mut sh = self.shared.borrow_mut();
        sh.now = sh.now.max(target);
        s
    }

    /// Answers this engine waits for.
    pub(super) fn in_flight(&self) -> usize {
        self.shared.borrow().waiting.len()
    }

    /// Those of them that the page waits for.
    fn wanted(&self) -> usize {
        let sh = self.shared.borrow();
        let all = sh.waiting.values();
        all.filter(|jobs| !jobs.iter().all(|j| sh.behind(j)))
            .count()
    }

    /// When the last request that another engine of the page waits for was sent.
    fn others_since(&self) -> Option<f64> {
        let frames = self.frame_tree()?;
        let frames = frames.borrow();
        if frames.others.is_empty() {
            return None;
        }
        let net = self.net()?;
        let net = net.borrow();
        let theirs = net.in_flight().filter(|(t, ..)| frames.others.contains(t));
        theirs.map(|(.., since)| since as f64).reduce(f64::max)
    }

    /// The URL and the time of sending of each request on its way that this engine waits for.
    fn on_the_way<T>(&self, of: impl Fn(&str, u64) -> T) -> Vec<T> {
        let Some(net) = self.net().filter(|_| self.in_flight() > 0) else {
            return Vec::new();
        };
        let (net, sh) = (net.borrow(), self.shared.borrow());
        net.in_flight()
            .filter(|(ticket, ..)| {
                let jobs = sh.waiting.get(ticket);
                jobs.is_some_and(|jobs| !jobs.iter().all(|j| sh.behind(j)))
            })
            .map(|(_, url, since)| of(url, since))
            .collect()
    }

    /// Collects the answers that came (waiting up to `wait_ms` for the first, this engine's or
    /// another's) and takes its own. How long it waited, and whether any came.
    pub(crate) fn arrivals(&mut self, env: &dyn pageon_env::Env, wait_ms: u64) -> (u64, bool) {
        let Some(net) = self.net() else {
            return (0, false);
        };
        let now = self.shared.borrow().now as u64;
        let (waited, came) = net.borrow_mut().poll(env, now, wait_ms);
        self.take_answers();
        (waited, came)
    }

    /// Queues the work parked on answers that are here, in the order they came, whichever
    /// engine collected them. Whether there was any.
    fn take_answers(&mut self) -> bool {
        let Some(net) = self.net().filter(|_| self.in_flight() > 0) else {
            return false;
        };
        let mut sh = self.shared.borrow_mut();
        let (asked, sent): (Vec<u64>, Vec<u64>) =
            (sh.waiting.keys()).partition(|t| crate::dom::service_workers::asked(**t));
        let mut landed = net.borrow().landed(sent);
        landed.extend(asked.into_iter().filter(|t| sh.service.answered(*t)));
        for t in &landed {
            for job in sh.waiting.remove(t).unwrap_or_default() {
                match job {
                    crate::realm::Parked::Request(mut p) => {
                        p.arrived = true;
                        sh.requests.push_back(*p);
                    }
                    crate::realm::Parked::Script(j) => sh.scripts.push_back(j),
                }
            }
        }
        !landed.is_empty()
    }

    /// The session's network state (shared by the engine's realms).
    pub(super) fn net(&self) -> Option<Rc<RefCell<pageon_net::Net>>> {
        self.realms.first().map(|(_, r)| r.st.borrow().net.clone())
    }

    /// Sends one script request, or takes the answer that came for it. An answer is a task: an
    /// immediate one is due in 1 ms, as none is faster in a browser; one more failure of the same
    /// address takes longer.
    pub(crate) fn send(&mut self, mut p: crate::realm::Pending, env: &dyn pageon_env::Env) {
        let Some(realm) = self.realm(p.realm).cloned() else {
            return;
        };
        if crate::dom::net::dropped(&realm, &p.done) {
            return;
        }
        if p.answer.is_none() {
            let net = realm.st.borrow().net.clone();
            match self.request(&net, p.req.clone(), env) {
                Ok(r) => p.answer = Some(r),
                Err(ticket) => {
                    self.park(ticket, crate::realm::Parked::Request(Box::new(p)));
                    return;
                }
            }
        }
        let mut sh = self.shared.borrow_mut();
        let later = sh.failed(&p.req, matches!(p.answer, Some(Err(_))));
        p.again = later > 0.0;
        let due = sh.stamp(later + if p.arrived { 0.0 } else { 1.0 });
        sh.mail.insert(due, crate::realm::Mail::Answer(Box::new(p)));
    }

    /// Runs the task `key` of the mail queue.
    pub(crate) fn mail(&mut self, key: crate::realm::Due) {
        use crate::realm::Mail;
        let mail = {
            let mut sh = self.shared.borrow_mut();
            let mail = sh.mail.remove(&key);
            if !matches!(mail, Some(Mail::Answer(_))) {
                sh.tick();
            }
            mail
        };
        match mail {
            Some(Mail::Port {
                realm,
                to,
                data,
                ports,
            }) => {
                let (_, fired) = self.guarded(|e| {
                    e.with_cx(realm, |cx| crate::dom::basics::deliver(cx, to, data, ports));
                });
                self.terminated(fired, "message");
            }
            Some(Mail::Cast { realm, to, cast }) => {
                let (_, fired) = self.guarded(|e| {
                    e.with_cx(realm, |cx| crate::dom::broadcast::deliver(cx, to, &cast));
                });
                self.terminated(fired, "message");
            }
            Some(Mail::News { realm, news }) => {
                let (_, fired) = self.guarded(|e| {
                    e.with_cx(realm, |cx| crate::dom::services::deliver(cx, news));
                });
                self.terminated(fired, "task");
            }
            Some(Mail::Idb { realm, news }) => {
                let (_, fired) = self.guarded(|e| {
                    e.with_cx(realm, |cx| {
                        crate::cv::engine_script(|| crate::indexeddb::deliver(cx, news))
                    });
                });
                self.terminated(fired, "task");
            }
            Some(Mail::Worker(m)) => self.worker_mail(m),
            Some(Mail::Frame(m)) => self.frame_mail(&m),
            Some(Mail::Answer(p)) => {
                let crate::realm::Pending {
                    realm,
                    answer: Some(result),
                    done,
                    ..
                } = *p
                else {
                    return;
                };
                let (_, fired) = self.guarded(|e| {
                    e.with_cx(realm, |cx| {
                        let _ = crate::dom::net::complete(cx, done, result);
                    });
                });
                self.terminated(fired, "network task");
            }
            None => {}
        }
    }

    /// Timers and messages pending.
    pub fn pending_timers(&self) -> usize {
        let sh = self.shared.borrow();
        sh.timers.len() + sh.mail.len() - sh.answers()
    }

    /// Requests without their answer yet.
    pub fn pending_requests(&self) -> usize {
        let sh = self.shared.borrow();
        sh.requests.len() + sh.answers() + self.in_flight()
    }

    /// Virtual ms until the next timer is due (`None` when no timer is pending).
    pub fn next_due_ms(&self) -> Option<u64> {
        let sh = self.shared.borrow();
        let &(due_us, _) = sh.timers.keys().next()?;
        let now_us = (sh.now * 1000.0) as u64;
        Some(due_us.saturating_sub(now_us).div_ceil(1000))
    }

    /// Virtual ms until the soonest pending timer the current action set (animation-frame
    /// and idle callbacks aside), if any.
    pub fn caused_due_ms(&self) -> Option<u64> {
        let sh = self.shared.borrow();
        let now_us = (sh.now * 1000.0) as u64;
        sh.timers
            .iter()
            .find(|(_, t)| t.caused && !t.frame && !t.idle)
            .map(|(&(due_us, _), _)| due_us.saturating_sub(now_us).div_ceil(1000))
    }

    /// The virtual time, with its fraction.
    pub fn now(&self) -> f64 {
        self.shared.borrow().now
    }

    /// The virtual time (ms since the Unix epoch).
    pub fn now_ms(&self) -> u64 {
        self.shared.borrow().now as u64
    }
}
