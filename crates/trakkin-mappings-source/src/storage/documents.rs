use anyhow::{Context, Result, ensure};
use serde_json::Value;
use zstd::bulk::{Compressor, Decompressor};

use super::catalog::NativeDocument;
use crate::projection::State;

const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;

// This dictionary is part of the stored document format.
const DICTIONARY: &[u8] = br#"{"counts":{},"display_title":"","kind":"","links":[{"field":"","reference":""}],"media_class":"","parent":null,"poster_url":null,"reference":"://","relations":[],"released":{},"revision":0,"source_url":"https://","state":"present","status":null,"targets":[],"titles":[""],"year":null}"#;

pub(super) struct Encoder(Compressor<'static>);

#[derive(Default)]
pub(super) struct Decoder(Option<Decompressor<'static>>);

impl Encoder {
    pub fn new() -> Result<Self> {
        Ok(Self(Compressor::with_dictionary(1, DICTIONARY)?))
    }

    pub fn encode(&mut self, mut document: Value) -> Result<Vec<u8>> {
        let fields = document
            .as_object_mut()
            .context("Expected catalog document")?;
        fields.retain(|name, value| {
            !matches!(
                name.as_str(),
                "hash" | "native_id" | "first_date" | "last_date"
            ) && !value.is_null()
                && !value.as_array().is_some_and(Vec::is_empty)
        });
        let raw = serde_json::to_vec(&document)?;
        if raw.len() <= MAX_FRAME_BYTES {
            let compressed = self.0.compress(&raw)?;
            if compressed.len() < raw.len() {
                return Ok(compressed);
            }
        }
        Ok(raw)
    }
}

impl Decoder {
    pub fn decode(&mut self, bytes: &[u8], hash: &[u8]) -> Result<NativeDocument> {
        let raw;
        let json = if bytes.starts_with(b"{") {
            bytes
        } else {
            raw = self.decompress(bytes)?;
            &raw
        };
        let mut document: NativeDocument = serde_json::from_slice(json)?;
        if document.state != State::Invalid {
            document.hash = hex::encode(hash);
        }
        Ok(document)
    }

    fn decompress(&mut self, bytes: &[u8]) -> Result<Vec<u8>> {
        let size = zstd::zstd_safe::get_frame_content_size(bytes)
            .map_err(|_| anyhow::anyhow!("Invalid compressed native document"))?
            .context("Missing native document size")?;
        ensure!(
            size <= MAX_FRAME_BYTES as u64,
            "Native document exceeds frame size limit"
        );
        let decoder = match self.0.as_mut() {
            Some(decoder) => decoder,
            None => self.0.insert(Decompressor::with_dictionary(DICTIONARY)?),
        };
        Ok(decoder.decompress(bytes, size as usize)?)
    }
}
