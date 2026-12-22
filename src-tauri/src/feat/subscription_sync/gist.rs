use super::{Result, State};
use reqwest::{Client, RequestBuilder, StatusCode};
use serde::Deserialize;
use serde_json::json;
use std::{collections::HashMap, time::Duration};

const FILE: &str = "clash-verge-rev.subscriptions.v1.enc";

pub(super) struct GitHub<'a> {
    pub client: &'a Client,
    pub api: &'a str,
    pub token: &'a str,
}

pub(super) fn client() -> Result<Client> {
    Client::builder()
        .user_agent("Clash-Verge-Rev")
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(35))
        .build()
        .map_err(|_| State::Offline)
}

#[derive(Deserialize)]
struct Gist {
    id: String,
    public: bool,
    files: HashMap<String, File>,
    #[serde(default)]
    truncated: bool,
    #[serde(default)]
    history: Vec<Revision>,
}

#[derive(Deserialize)]
struct Revision {
    version: String,
}

#[derive(Deserialize)]
struct File {
    content: Option<String>,
    #[serde(default)]
    truncated: bool,
}

pub(super) struct Snapshot {
    pub id: String,
    pub version: String,
    pub previous: Option<String>,
    pub body: String,
    parts: usize,
}

impl GitHub<'_> {
    async fn send(&self, request: RequestBuilder) -> Result<reqwest::Response> {
        let response = request
            .bearer_auth(self.token)
            .send()
            .await
            .map_err(|_| State::Offline)?;
        match response.status() {
            StatusCode::OK | StatusCode::CREATED => Ok(response),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(State::Token),
            StatusCode::PRECONDITION_FAILED | StatusCode::CONFLICT => Err(State::Conflict),
            StatusCode::NOT_FOUND => Err(State::Missing),
            _ => Err(State::Offline),
        }
    }

    pub async fn discover(&self) -> Result<Vec<String>> {
        let mut found = Vec::new();
        // Only advance the page number. Never forward the bearer token to a Link URL.
        for page in 1..=1000 {
            let response = self
                .send(self.client.get(format!("{}/gists?per_page=100&page={page}", self.api)))
                .await?;
            let mut more = false;
            for header in response.headers().get_all(reqwest::header::LINK) {
                for link in header.to_str().map_err(|_| State::Incomplete)?.split(',') {
                    let (_, relation) = link.split_once(';').ok_or(State::Incomplete)?;
                    match relation.trim() {
                        "rel=\"next\"" => more = true,
                        "rel=\"prev\"" | "rel=\"last\"" | "rel=\"first\"" => (),
                        _ => return Err(State::Incomplete),
                    }
                }
            }
            let list: Vec<Gist> = response.json().await.map_err(|_| State::Incomplete)?;
            for gist in list.into_iter().filter(|g| !g.public) {
                if gist.truncated {
                    return Err(State::Incomplete);
                }
                if gist.files.contains_key(FILE) {
                    check_id(&gist.id)?;
                    if found.contains(&gist.id) {
                        return Err(State::Incomplete);
                    }
                    found.push(gist.id);
                }
            }
            if !more {
                return Ok(found);
            }
        }
        Err(State::Incomplete)
    }

    pub async fn read(&self, id: &str) -> Result<Snapshot> {
        check_id(id)?;
        let mut gist: Gist = self
            .send(self.client.get(format!("{}/gists/{id}", self.api)))
            .await?
            .json()
            .await
            .map_err(|_| State::Incomplete)?;
        if gist.public || gist.id != id {
            return Err(State::Missing);
        }
        if gist.truncated {
            return Err(State::Incomplete);
        }
        let mut history = gist.history.into_iter();
        let version = history
            .next()
            .filter(|r| !r.version.is_empty())
            .ok_or(State::Incomplete)?
            .version;
        let mut body = String::new();
        let mut parts = 0;
        while let Some(file) = gist.files.remove(&filename(parts)) {
            if file.truncated {
                return Err(State::Incomplete);
            }
            let data = file
                .content
                .filter(|s| !s.is_empty() && s.len() <= PART_SIZE)
                .ok_or(State::Incomplete)?;
            body.push_str(&data);
            parts += 1;
        }
        if parts == 0 || gist.files.keys().any(|k| k.starts_with(FILE)) {
            return Err(State::Incomplete);
        }
        Ok(Snapshot {
            version,
            previous: history.next().map(|revision| revision.version),
            body,
            id: gist.id,
            parts,
        })
    }

    pub async fn create(&self, cipher: &str) -> Result<Snapshot> {
        self.commit(
            self.client
                .post(format!("{}/gists", self.api))
                .json(&json!({"public":false,"files":files(cipher,0)?})),
            None,
            cipher,
        )
        .await
    }

    pub async fn update(&self, head: &Snapshot, cipher: &str) -> Result<Snapshot> {
        // Gists do not support conditional PATCH. Recheck immediately before writing
        // and only advance the baseline if a fresh GET confirms our entire ciphertext.
        self.commit(
            self.client
                .patch(format!("{}/gists/{}", self.api, head.id))
                .json(&json!({"files":files(cipher,head.parts)?})),
            Some(&head.id),
            cipher,
        )
        .await
    }

    async fn commit(&self, request: RequestBuilder, expected: Option<&str>, cipher: &str) -> Result<Snapshot> {
        #[derive(Deserialize)]
        struct Written {
            id: String,
        }
        let written: Written = self.send(request).await?.json().await.map_err(|_| State::Incomplete)?;
        if expected.is_some_and(|id| id != written.id) {
            return Err(State::Missing);
        }
        let head = self.read(&written.id).await?;
        if head.body != cipher {
            return Err(State::Conflict);
        }
        Ok(head)
    }
}

// GitHub inlines up to 1 MB per file and 300 files per Gist. Split only the encrypted
// ASCII envelope, so even large local profiles never require a token on a raw host.
const PART_SIZE: usize = 900_000;
fn filename(i: usize) -> String {
    if i == 0 { FILE.to_owned() } else { format!("{FILE}.{i}") }
}

fn files(cipher: &str, previous: usize) -> Result<serde_json::Map<String, serde_json::Value>> {
    let mut files = serde_json::Map::new();
    let count = cipher.len().div_ceil(PART_SIZE);
    if count > 300 {
        return Err(State::Incomplete);
    }
    for i in 0..count {
        files.insert(
            filename(i),
            json!({"content":&cipher[i*PART_SIZE..cipher.len().min((i+1)*PART_SIZE)]}),
        );
    }
    for i in count..previous {
        files.insert(filename(i), serde_json::Value::Null);
    }
    Ok(files)
}

fn check_id(id: &str) -> Result<()> {
    if id.is_empty() || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(State::Incomplete);
    }
    Ok(())
}
