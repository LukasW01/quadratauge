use crate::ytdlp::YOUTUBE_DL_COMMAND;
use async_trait::async_trait;
use reqwest::Client;
use songbird::input::{
    AudioStream, AudioStreamError, AuxMetadata, Compose, Input, YoutubeDl, core::io::MediaSource,
    metadata::YoutubeDlOutput,
};
use std::error::Error;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::process::Command;

#[derive(Deserialize)]
struct Availability {
    available_at: Option<u64>,
}

/// A wrapper of songbird's [`YoutubeDl`], but respects the `available_at` timestamp reported
/// by yt-dlp. YouTube attaches pre-roll ads to some player clients and rejects requests for
/// the stream with `403 Forbidden` until the ad could have been skipped.
pub struct YouTube {
    ytdl: YoutubeDl<'static>,
    query: String,
    metadata: Option<AuxMetadata>,
}

impl YouTube {
    /// Creates a source from an URL or a yt-dlp search like `ytsearch1:Hey Jude Beatles`
    pub fn new(client: Client, query: String) -> Self {
        Self {
            ytdl: YoutubeDl::new(client, query.clone()),
            query,
            metadata: None,
        }
    }

    async fn query(&mut self) -> Result<(YoutubeDlOutput, Availability), AudioStreamError> {
        let output = Command::new(YOUTUBE_DL_COMMAND)
            .args([
                "-j",
                &self.query,
                "-f",
                "ba[abr>0][vcodec=none]/best",
                "--no-playlist",
            ])
            .output()
            .await
            .map_err(|err| AudioStreamError::Fail(Box::new(err)))?;
        if !output.status.success() {
            return Err(AudioStreamError::Fail(
                format!(
                    "{YOUTUBE_DL_COMMAND} failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                )
                .into(),
            ));
        }
        let line = output
            .stdout
            .split(|&byte| byte == b'\n')
            .find(|line| !line.is_empty())
            .ok_or_else(|| {
                AudioStreamError::Fail(format!("no results found for '{}'", self.query).into())
            })?;

        let result: YoutubeDlOutput =
            serde_json::from_slice(line).map_err(|err| AudioStreamError::Fail(Box::new(err)))?;
        let availability: Availability =
            serde_json::from_slice(line).map_err(|err| AudioStreamError::Fail(Box::new(err)))?;
        self.metadata = Some(result.as_aux_metadata());
        Ok((result, availability))
    }
}

impl From<YouTube> for Input {
    fn from(source: YouTube) -> Self {
        Input::Lazy(Box::new(source))
    }
}

#[async_trait]
impl Compose for YouTube {
    fn create(&mut self) -> Result<AudioStream<Box<dyn MediaSource>>, AudioStreamError> {
        Err(AudioStreamError::Unsupported)
    }

    async fn create_async(
        &mut self,
    ) -> Result<AudioStream<Box<dyn MediaSource>>, AudioStreamError> {
        // panic safety: `query` should have ensured > 0 results if `Ok`
        let (result, availability) = self.query().await?;
        if let Some(wait) = availability.available_at.and_then(|timestamp| {
            (UNIX_EPOCH + Duration::from_secs(timestamp))
                .duration_since(SystemTime::now())
                .ok()
        }) {
            debug!("⏳ Waiting {wait:.1?} until YouTube serves the stream");
            tokio::time::sleep(wait).await;
        }

        self.ytdl.get_stream(&result).await
    }

    fn should_create_async(&self) -> bool {
        true
    }

    async fn aux_metadata(&mut self) -> Result<AuxMetadata, AudioStreamError> {
        if let Some(metadata) = &self.metadata {
            return Ok(metadata.clone());
        }

        self.query().await?;

        self.metadata.clone().ok_or_else(|| {
            let msg: Box<dyn Error + Send + Sync + 'static> =
                "Failed to instantiate any metadata... Should be unreachable.".into();
            AudioStreamError::Fail(msg)
        })
    }
}
