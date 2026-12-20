use super::*;
use std::io::Read;

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct Record {
    name: String,
    url: String,
    url_resolved: String,
    country: String,
    countrycode: String,
    tags: String,
    codec: String,
    bitrate: u32,
}

fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn stream(s: &str) -> bool {
    (s.starts_with("https://") || s.starts_with("http://")) && !s.contains(char::is_control)
}
pub(super) fn decode(reader: impl Read) -> Result<Vec<Entry>, String> {
    let rows: Vec<Record> =
        serde_json::from_reader(reader.take(2_000_000)).map_err(|_| "Invalid catalog response")?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let mut url = row.url_resolved.trim().to_owned();
            let original = row.url.trim().to_owned();
            if !stream(&url) {
                url = original.clone();
            }
            if !stream(&url) {
                return None;
            }
            let name = clean(&row.name);
            Some(Entry {
                station: Station {
                    name: if name.is_empty() {
                        derive_name_from_url(&url)
                    } else {
                        name
                    },
                    url,
                    country: clean(&row.country),
                    genre: clean(&row.tags),
                    format: clean(&row.codec),
                    favorite: false,
                },
                original,
                code: clean(&row.countrycode),
                rate: row.bitrate,
            })
        })
        .collect())
}

pub(super) fn fetch(query: Query) -> Result<Vec<Entry>, String> {
    let agent = crate::audio::engine::build_http_agent();
    let offset = (query.page * 25).to_string();
    let [name, country, tag] = query.fields;
    for host in ["de1", "nl1", "at1"] {
        let mut req = agent
            .get(&format!(
                "https://{host}.api.radio-browser.info/json/stations/search"
            ))
            .timeout(Duration::from_secs(8))
            .set(
                "User-Agent",
                concat!("ASCII-Radio/", env!("CARGO_PKG_VERSION")),
            )
            .query("limit", "25")
            .query("offset", &offset)
            .query("hidebroken", "true")
            .query("order", "clickcount")
            .query("reverse", "true");
        for (k, v) in [
            ("name", name.trim()),
            ("country", country.trim()),
            ("tag", tag.trim()),
        ] {
            if !v.is_empty() {
                req = if k == "country" && v.len() == 2 && v.is_ascii() {
                    req.query("countrycode", &v.to_ascii_uppercase())
                } else {
                    req.query(k, v)
                };
            }
        }
        req = match QUALITY[query.quality] {
            "Any" => req,
            "FLAC" => req.query("codec", "FLAC"),
            rate => req.query("bitrateMin", rate),
        };
        if let Ok(resp) = req.call() {
            if let Ok(entries) = decode(resp.into_reader()) {
                return Ok(entries);
            }
        }
    }
    Err("Catalog unavailable. Press / then Enter to retry.".into())
}
