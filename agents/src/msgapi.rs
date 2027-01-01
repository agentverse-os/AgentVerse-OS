//! What the app has of the dialogue in the messengers (180; the shapes): what the card of a channel says of it, the switch of a bot, the marks of a chat — which of its messages came from there, whether the answers went back —, "Retry" of an answer that did not go.
use crate::bots;
use crate::channels::{self, Channel};
use crate::msgrows as rows;
use crate::{msgrun, slack, App, ApiError};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

type R = Result<Json<Value>, ApiError>;
/// The marks of one chat, the newest so many.
const MARKS: i64 = 500;

/// What the card of channel `c` says besides (channels.rs `public`): whether the bots may answer there and do, who does and in which topic — in Slack in which channel —, what does not go. None — it is a channel that only tells its notices.
pub fn card(app: &App, c: &Channel) -> Option<Value> {
    if !matches!(c.kind.as_str(), "telegram" | slack::KIND) { return None }
    let mut v = json!({ "talk": c.talk, "can_talk": c.is_private() });
    // (where the rights and the keys of his app are)
    if c.kind == slack::KIND { v["page"] = json!(slack::page_of(&c.slack.app)); }
    if !c.talk { return Some(v) }
    let day = crate::routines::owner_date(app, msgrun::now_ms() / 1000);
    let (chat, places, trouble, strangers) = app.store.read(|x| Ok((rows::chat(x, &c.id)?, rows::places(x, "channel = ?1 AND bot != '' ORDER BY at, bot", &[&c.id])?, match rows::trouble(x, &slack::web_of(&c.ear()))? { Some(t) => Some(t), None => rows::trouble(x, &c.ear())? }, rows::strangers(x, &c.ear(), &day)?))).unwrap_or_default();
    let first = |bot: &str| app.store.read(|x| rows::first(x, &c.id, bot)).unwrap_or(true);
    v["bots"] = json!(places.iter().map(|p| {
        let mut b = json!({ "bot": p.bot, "on": p.answers, "first": first(&p.bot), "topic": p.place.as_ref().filter(|_| slack::left(p) || !slack::unready(p)).map(|_| p.name.as_str()), "error": p.error });
        // (he has gone out of the bot's channel, and is asked back once there is something for him)
        if slack::left(p) { b["left"] = json!(true); }
        b
    }).collect::<Vec<_>>());
    // (what is wrong with the topics of this chat: none can be made)
    v["topics_error"] = json!(chat.error);
    // … and why the bot is not heard, since when: `network` | `taken` — another program listens to it, or takes a part of what comes — | `webhook` | `revoked` — of Slack which key: `app` | `bot` — | `scope` — a right is missing — | `off` — Socket Mode is — | `core` | `store` | `telegram` | `slack`, with its own words
    v["silent"] = trouble.map_or(Value::Null, |(code, words, since)| json!({ "why": code, "words": words, "since": since }));
    v["strangers_today"] = json!(strangers);
    // (what he has in Slack of another app of his: channels where nobody answers him any more. `card` — that one stands here still)
    if let Some((rooms, card)) = Some(c).filter(|c| c.kind == slack::KIND).and_then(|c| slack::former(app, c)) { v["former"] = json!({ "rooms": rooms, "card": card }); }
    Some(v)
}

/// The bots `on` answer in channel `ch` from now on; the topics come by themselves (msgpost.rs `places`).
pub fn switched(app: &App, ch: &str, on: &[String]) {
    let Ok(all) = bots::listed(app) else { return };
    let now = msgrun::now_ms();
    let r = app.store.tx(|c| { for (i, id) in on.iter().filter(|id| all.iter().any(|b| b.id == **id)).enumerate() { rows::switch(c, ch, id, true, now + i as i64)?; } Ok(()) });
    if let Err(e) = r { tracing::warn!("messengers: {e:#}"); }
    msgrun::wake(app);
}

#[derive(Deserialize)]
pub struct On { #[serde(default)] pub on: Option<bool>, #[serde(default)] pub first: Option<bool> }
/// `PUT /agents/api/notify/channels/{id}/bots/{bot} {on?, first?}`: the bot answers in that chat, or no more — his topic stays there —; he writes there first, or answers alone (msgfirst.rs). The first one switched on where nobody answered yet switches the dialogue itself on. The card of the channel comes back.
pub async fn switch(State(app): State<Arc<App>>, headers: axum::http::HeaderMap, Path((id, bot)): Path<(String, String)>, Json(b): Json<On>) -> R {
    let ch = channels::channels_strict(&app)?.into_iter().find(|c| c.id == id).ok_or_else(|| ApiError(StatusCode::NOT_FOUND, said!("channel not found").into()))?;
    bots::one(&app, &bot)?;
    if b.on.is_none() && b.first.is_none() { return Err(ApiError(StatusCode::BAD_REQUEST, said!("on, first must be yes or no").into())) }
    if b.on == Some(true) && !ch.talk { let _card = channels::update(State(app.clone()), headers, Path(id.clone()), Json(channels::ChannelBody { talk: Some(true), ..Default::default() })).await?; }
    let now = msgrun::now_ms();
    if let Some(on) = b.on { if app.store.tx(|c| rows::switch(c, &id, &bot, on, now))? { tracing::info!("channel “{}”: bot {bot} {}", ch.name, if on { "answers here" } else { "does not answer here any more" }); } }
    if let Some(first) = b.first { app.store.tx(|c| rows::set_first(c, &id, &bot, first))?; }
    channels::listeners(&app);
    msgrun::wake(&app);
    app.hub.notify_changed();
    let c = channels::channels_strict(&app)?.into_iter().find(|c| c.id == id).ok_or_else(|| ApiError(StatusCode::NOT_FOUND, said!("channel not found").into()))?;
    Ok(Json(channels::public(&app, &c, &channels::bindings_strict(&app)?)))
}

/// `GET /agents/api/messengers/marks/{workspace}/{chat}`: the messages of the owner's that came into the chat from a messenger, oldest first: `id`; `qid` — how the message is known in the feed (`in:<n>`; an answer to a question of the bot's is known by its place, `seq`) —; `via`; `at` — when he said it; `state` — `waits` | `done`; of an answer
/// `went` — `sent` | `failed` | none yet —, when (`went_at`), why not (`error`), `cut` — only the start of it went —, `end` — the event of the feed it ended with, `files` — how many files have gone with it; `voice` — he has spoken it.
pub async fn marks(State(app): State<Arc<App>>, Path((ws, chat)): Path<(String, String)>) -> R {
    if !crate::ids::plain_id(&ws) || !crate::ids::plain_id(&chat) { return Err(ApiError(StatusCode::BAD_REQUEST, "chat".into())) }
    let list = channels::channels(&app);
    let l = app.store.read(|c| {
        let mut out = Vec::new();
        for w in rows::marked(c, &ws, &chat, MARKS)? {
            // (a line of the service's in place of an answer is not marked: there is no answer it would stand under)
            let answer = rows::outs(c, "word = ?1 AND kind = 'answer' AND key NOT LIKE 'l:%' ORDER BY id DESC LIMIT 1", &[&w.id])?.pop();
            let via = list.iter().find(|x| x.id == w.channel).map_or(if w.key.starts_with("sl:") { slack::KIND } else { "telegram" }, |x| x.kind.as_str()).to_string();
            let mut v = json!({ "id": w.id, "via": via, "at": w.at, "state": if w.state == "done" { "done" } else { "waits" } });
            if w.ask.is_none() { v["qid"] = json!(format!("in:{}", w.inbox.unwrap_or(0))); }
            if let Some(n) = w.began { v["seq"] = json!(n); }
            if w.heard.values().any(|s| rows::spoken(s)) { v["voice"] = json!(true); }
            if answer.is_some() || w.went == "failed" || w.ended.is_some() && w.went == "sent" {
                if let Some(n) = w.ended { v["end"] = json!(n); }
                if !w.went.is_empty() { v["went"] = json!(w.went); v["went_at"] = json!(w.went_at); }
                if let Some(e) = &w.error { v["error"] = json!(e); }
                if answer.as_ref().is_some_and(|o| o.body["cut"] == true) { v["cut"] = json!(true); }
                let files = rows::gave(c, w.id)?;
                if files > 0 { v["files"] = json!(files); }
            }
            out.push(v);
        }
        Ok(out)
    })?;
    Ok(Json(json!({ "marks": l })))
}

/// `POST /agents/api/messengers/words/{id}/again`: "Retry" under an answer that did not go: it goes on from where it stopped.
pub async fn again(State(app): State<Arc<App>>, Path(id): Path<i64>) -> R {
    let gone = || ApiError(StatusCode::NOT_FOUND, said!("no such message").into());
    let w = app.store.read(|c| rows::word(c, id))?.ok_or_else(gone)?;
    if !channels::channels_strict(&app)?.iter().any(|c| c.id == w.channel && c.talks()) { return Err(ApiError(StatusCode::CONFLICT, said!("The bots do not answer in this channel any more: turn them on in Settings").into())) }
    let n = app.store.tx(|c| {
        // (the way of before is not given up: the messenger's own was refused)
        let n = c.execute("UPDATE msgr_out SET state = 'waiting', tries = 0, next_at = 0, error = NULL, done_at = NULL, at = ?2 WHERE (word = ?1 OR key LIKE 'f:a:' || ?1 || ':%') AND kind != 'note' AND state = 'failed'", params![id, msgrun::now_ms()])?;
        if n > 0 { c.execute("UPDATE msgr_words SET went = '', went_at = NULL, error = NULL WHERE id = ?1 AND went = 'failed'", [id])?; c.execute("UPDATE msgr_places SET again = 0, next_at = 0 WHERE channel = ?1 AND bot = ?2", params![w.channel, w.bot])?; }
        Ok(n)
    })?;
    if n == 0 { return Err(ApiError(StatusCode::CONFLICT, said!("there is nothing to send again: the answer has gone or is on its way").into())) }
    app.hub.messenger_changed(&w.workspace, &w.chat);
    msgrun::wake(&app);
    Ok(Json(json!({ "ok": true })))
}
