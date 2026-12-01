use crate::{error::Error, handler::voice::TrackErrorHandler, http::get_http_client};
use bot_yt_playlist::YouTube;
use serenity::{
    all::{Guild, GuildId},
    cache::CacheRef,
    client::Context,
    model,
    model::application::CommandInteraction,
};
use songbird::{
    Songbird,
    events::{Event, TrackEvent},
    input::Input,
    tracks::Track,
    tracks::TrackHandle,
};
use std::sync::Arc;

pub fn get_active_voice_channel_id<E>(
    guild: CacheRef<'_, GuildId, Guild, E>,
    user_id: model::id::UserId,
) -> Option<model::id::ChannelId> {
    guild
        .voice_states
        .get(&user_id)
        .and_then(|voice_state| voice_state.channel_id)
}

#[allow(clippy::result_large_err)]
pub async fn join(
    ctx: &Context,
    command: &CommandInteraction,
) -> Result<
    (
        Arc<Songbird>,
        Arc<serenity::prelude::Mutex<songbird::Call>>,
        GuildId,
    ),
    Error,
> {
    let manager = get_songbird(ctx).await;
    let guild_id = command.guild_id.ok_or(Error::Command {
        message: ":x: *To use this command, you must be on a server*".to_string(),
    })?;
    let channel_id = ctx
        .cache
        .guild(guild_id)
        .and_then(|guild_cache_ref| get_active_voice_channel_id(guild_cache_ref, command.user.id))
        .ok_or(Error::Join)?;
    debug!("Try to join guild with id: {:?}", guild_id);
    // Skip channel join if already connected
    if let Some(call) = manager.get(guild_id) {
        let has_current_connection = {
            let handler = call.lock().await;
            handler.current_connection().is_some()
        };
        if has_current_connection {
            debug!("Bot is already connected to a channel in the guild.");
            return Ok((manager, call, guild_id));
        }
    }
    // Construct the call for the channel, don't join just yet
    let call = manager.join(guild_id, channel_id).await.map_err(|err| {
        error!("Unable to construct call for channel: {err:?}");
        Error::Join
    })?;
    // Join the channel, this is scoped to drop the lock as soon as possible
    {
        let mut locked_call = call.lock().await;
        locked_call.join(channel_id).await.map_err(|err| {
            error!("Voice channel join failed: {err:?}");
            Error::Join
        })?;
    }
    Ok((manager, call, guild_id))
}

pub async fn add_song(
    context: &Context,
    call: Arc<serenity::prelude::Mutex<songbird::Call>>,
    payload: String,
    is_url: bool,
) -> Result<(songbird::input::AuxMetadata, TrackHandle), songbird::input::AuxMetadataError> {
    debug!("Add song to playlist: '{payload}'");
    let request_client = get_http_client(context).await;
    // Create the YoutubeDL source from url or search string
    let source = if is_url {
        YouTube::new(request_client, payload)
    } else {
        YouTube::new(request_client, format!("ytsearch1:{payload}"))
    };
    let mut handler = call.lock().await;

    // Extract metadata and enqueue the source
    let mut input: Input = source.into();
    let metadata = input.aux_metadata().await?;

    let track = Track::new_with_data(input, Arc::new(metadata.clone()));
    let track_handle = handler.enqueue(track).await;
    if let Err(err) = track_handle.add_event(Event::Track(TrackEvent::Error), TrackErrorHandler) {
        warn!("Unable to register track error handler: {err}");
    }

    Ok((metadata, track_handle))
}

pub async fn get_songbird(ctx: &Context) -> Arc<Songbird> {
    songbird::get(ctx)
        .await
        .expect("Failed to get songbird manager")
}
