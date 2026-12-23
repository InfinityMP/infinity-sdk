// SPDX-License-Identifier: AGPL-3.0-or-later
//! A Discord for one computer: whoever is to log in there is chosen from a page, or is somebody new. The rest of a
//! sign-in is the network's own.

use crate::fnv;
use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderValue, header};
use axum::response::{Html, Response};
use axum::routing::get;
use identity::discord::DiscordLinks;
use identity::http::Accounts;
use identity::oauth::{BoxFut, DiscordApi, DiscordUser, OAuth};
use std::sync::Arc;

const PAGE: &str = "/discord-stand-in";

/// The Discord account of the one with this name, made in 2015 or 2016.
pub fn account(name: &str) -> String {
    (100_000_000_000_000_000 + fnv(&name.to_ascii_lowercase()) % 100_000_000_000_000_000).to_string()
}

struct StandIn;

/// The code of a login here is the name.
impl DiscordApi for StandIn {
    fn exchange(&self, code: &str, _: &str) -> BoxFut<Result<String, String>> {
        let name = code.to_string();
        Box::pin(async move { Ok(name) })
    }

    fn me(&self, access: &str) -> BoxFut<Result<DiscordUser, String>> {
        let username = access.to_ascii_lowercase();
        let user = DiscordUser { id: account(access), username, global_name: Some(access.into()), avatar: None };
        Box::pin(async move { Ok(user) })
    }

    fn join(&self, _: &str, _: &str, _: &str, _: &[String]) -> BoxFut<Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
}

/// These accounts, with a sign-in through this Discord.
pub fn with(accounts: Accounts, identity: &str) -> Accounts {
    let links = DiscordLinks {
        token: "nobody-asks-for-links-on-this-computer".into(),
        invite_url: None,
        min_account_age_days: 0,
        required: false,
        delete_untied_after_hours: 0,
        custom_message: None,
        ..DiscordLinks::default()
    };
    let oauth = OAuth::new("100000000000000001", identity, None, Vec::new(), Vec::new(), Arc::new(StandIn));
    accounts.with_discord(Some(Arc::new(links))).with_oauth(Some(Arc::new(oauth)))
}

#[derive(serde::Deserialize)]
struct Login {
    state: String,
}

/// Where the Identity service sends the browser: "log in" as one of the players, or as somebody new.
async fn page(State(players): State<Arc<Vec<String>>>, Query(q): Query<Login>) -> Html<String> {
    let state: String = q.state.chars().filter(|c| c.is_ascii_alphanumeric() || "-_".contains(*c)).collect();
    let one = |p: &String| format!("<p><button name=code value='{p}'>{p}</button></p>");
    Html(format!(
        "<!doctype html><meta charset=utf-8><title>Not Discord</title><h1>Who logs in to Discord?</h1>\
         <p>This stands in for Discord on this computer.</p>\
         <form action=/discord/callback><input type=hidden name=state value='{state}'>{}</form>\
         <form action=/discord/callback><input type=hidden name=state value='{state}'>\
         <input name=code required maxlength=16 pattern='[A-Za-z0-9_.\\-]+' placeholder='somebody new'> <button>Log in</button></form>",
        players.iter().map(one).collect::<String>()
    ))
}

/// The Identity service, which sends browsers here and not to Discord.
pub fn route(identity: Router, players: &[String]) -> Router {
    let here = Router::new().route(PAGE, get(page)).with_state(Arc::new(players.to_vec()));
    identity.merge(here).layer(axum::middleware::map_response(|mut r: Response| async move {
        let to = r.headers().get(header::LOCATION).and_then(|v| v.to_str().ok()).unwrap_or_default();
        if to.starts_with("https://discord.com/") {
            let state = to.split(['?', '&']).find_map(|kv| kv.strip_prefix("state=")).unwrap_or_default();
            let there = HeaderValue::from_str(&format!("{PAGE}?state={state}")).expect("it came in a header");
            r.headers_mut().insert(header::LOCATION, there);
        }
        r
    }))
}
