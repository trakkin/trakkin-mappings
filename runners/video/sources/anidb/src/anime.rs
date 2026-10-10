use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use roxmltree::{Document, NS_XML_URI, Node, ParsingOptions};
use serde::Serialize;
use serde_json::{Value, json};

use crate::episode::Kind;

pub(super) const MYANIMELIST: &str = "2";
pub(super) const IMDB: &str = "43";
pub(super) const TMDB: &str = "44";

#[derive(Serialize)]
pub(super) struct Anime<'a> {
    pub id: u64,
    #[serde(rename = "type")]
    format: &'a str,
    restricted: bool,
    #[serde(flatten)]
    titles: Titles<'a>,
    startdate: Option<&'a str>,
    enddate: Option<&'a str>,
    picture: Option<&'a str>,
    relatedanime: Vec<Value>,
    resources: BTreeMap<&'a str, Vec<Vec<&'a str>>>,
    episodecount: u64,
    pub episodes: Vec<Episode<'a>>,
    pub extras: Vec<Episode<'a>>,
}

#[derive(Serialize)]
struct Titles<'a> {
    title: &'a str,
    title_language: Option<&'a str>,
    title_english: Option<&'a str>,
    title_native: Option<&'a str>,
    aliases: Vec<&'a str>,
}

#[derive(Serialize)]
pub(super) struct Episode<'a> {
    pub id: u64,
    epno: &'a str,
    #[serde(flatten)]
    pub kind: &'static Kind,
    pub number: u64,
    pub update: Option<&'a str>,
    length: Option<u64>,
    airdate: Option<&'a str>,
    titles: BTreeMap<&'a str, &'a str>,
}

pub(super) fn document(xml: &str) -> Result<Document<'_>> {
    Ok(Document::parse_with_options(
        xml,
        ParsingOptions {
            nodes_limit: 500_000,
            ..Default::default()
        },
    )?)
}

pub(super) fn parse<'a>(document: &'a Document<'_>, expected_id: &str) -> Result<Anime<'a>> {
    let anime = document.root_element();
    ensure!(
        anime.has_tag_name("anime") && anime.attribute("id") == Some(expected_id),
        "Mismatched AniDB anime ID"
    );
    let (episodes, extras) = episodes(anime)?;
    Ok(Anime {
        id: expected_id.parse()?,
        format: text(anime, "type").context("Missing anime type")?,
        restricted: anime.attribute("restricted") == Some("true"),
        titles: titles(anime)?,
        startdate: text(anime, "startdate"),
        enddate: text(anime, "enddate"),
        picture: text(anime, "picture"),
        relatedanime: related_anime(anime),
        resources: resources(anime),
        episodecount: text(anime, "episodecount")
            .context("Missing episode count")?
            .parse()?,
        episodes,
        extras,
    })
}

fn titles<'a>(anime: Node<'a, '_>) -> Result<Titles<'a>> {
    let mut main = None;
    let mut official = BTreeMap::new();
    let mut aliases = Vec::new();
    for title in group(anime, "titles", "title") {
        let Some(name) = title.text().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let lang = language(title);
        match (title.attribute("type"), lang) {
            (Some("main"), _) => main = Some((name, lang)),
            (Some("official"), Some(lang)) => {
                official.entry(lang).or_insert(name);
            }
            _ => {}
        }
        aliases.push(name);
    }
    let (title, title_language) = main.context("Missing main title")?;
    let native_languages: &[&str] = match title_language {
        Some("x-zht") => &["zh-Hans", "zh-Hant", "zh"],
        Some("x-kot") => &["ko"],
        Some("x-tht") => &["th"],
        _ => &["ja"],
    };
    Ok(Titles {
        title,
        title_language,
        title_english: official.get("en").copied(),
        title_native: native_languages
            .iter()
            .find_map(|&lang| official.get(lang).copied()),
        aliases,
    })
}

fn related_anime(anime: Node<'_, '_>) -> Vec<Value> {
    group(anime, "relatedanime", "anime")
        .filter_map(|node| {
            let id = node.attribute("id")?.parse::<u64>().ok()?;
            Some(json!({"id": id, "type": node.attribute("type")}))
        })
        .collect()
}

fn resources<'a>(anime: Node<'a, '_>) -> BTreeMap<&'a str, Vec<Vec<&'a str>>> {
    let mut resources = BTreeMap::new();
    for resource in group(anime, "resources", "resource") {
        let Some(kind @ (MYANIMELIST | IMDB | TMDB)) = resource.attribute("type") else {
            continue;
        };
        for entity in children(resource, "externalentity") {
            let identifiers = children(entity, "identifier")
                .map(|identifier| identifier.text().unwrap_or_default().trim())
                .collect();
            resources
                .entry(kind)
                .or_insert_with(Vec::new)
                .push(identifiers);
        }
    }
    resources
}

fn episodes<'a>(anime: Node<'a, '_>) -> Result<(Vec<Episode<'a>>, Vec<Episode<'a>>)> {
    let mut ids = BTreeSet::new();
    let mut regular = BTreeMap::new();
    let mut extras = BTreeMap::new();
    for node in group(anime, "episodes", "episode") {
        let id = node
            .attribute("id")
            .context("Missing episode ID")?
            .parse::<u64>()?;
        ensure!(
            id > 0 && ids.insert(id),
            "Invalid or duplicate episode ID {id}"
        );
        let position = children(node, "epno").next().context("Missing epno")?;
        let epno = position.text().context("Empty epno")?;
        let code = position.attribute("type").context("Missing epno type")?;
        let (kind, number) = Kind::parse(code, epno)?;
        let episode = Episode {
            id,
            epno,
            kind,
            number,
            update: node.attribute("update"),
            length: text(node, "length").map(str::parse).transpose()?,
            airdate: text(node, "airdate"),
            titles: children(node, "title")
                .filter_map(|title| Some((language(title)?, title.text()?)))
                .collect(),
        };
        let listings = if kind.regular() {
            &mut regular
        } else {
            &mut extras
        };
        ensure!(
            listings.insert((kind.code, number), episode).is_none(),
            "Duplicate episode number {epno}"
        );
    }
    Ok((
        regular.into_values().collect(),
        extras.into_values().collect(),
    ))
}

fn children<'a, 'i>(node: Node<'a, 'i>, tag: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(move |child| child.has_tag_name(tag))
}

fn group<'a, 'i>(
    node: Node<'a, 'i>,
    parent: &'static str,
    tag: &'static str,
) -> impl Iterator<Item = Node<'a, 'i>> {
    children(node, parent).flat_map(move |container| children(container, tag))
}

fn text<'a>(node: Node<'a, '_>, tag: &'static str) -> Option<&'a str> {
    children(node, tag).next()?.text().map(str::trim)
}

fn language<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    node.attribute((NS_XML_URI, "lang"))
}
