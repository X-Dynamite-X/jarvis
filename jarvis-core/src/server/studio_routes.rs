//! The dashboard's studio: make and change pictures, videos and sounds, see and hear them, and choose or add models.

use std::path::PathBuf;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use base64::Engine as _;
use image::GrayImage;
use serde::Deserialize;
use serde_json::{json, Value};
use tower_http::services::ServeFile;

use super::{error, AppState, Shared};
use crate::studio::models::{Card, Work};
use crate::studio::sound::cards::SoundCard;
use crate::studio::sound::{MixOrder, SoundOrder, TrackOrder};
use crate::studio::{library, FilmOrder, Order, Place, Source};

/// A picture of yours, or a mask, in base64.
const PICTURE_LIMIT: usize = 48 * 1024 * 1024;
/// A sound or a video of yours, as it is.
const SOUND_LIMIT: usize = 200 * 1024 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/studio", get(overview))
        .route("/api/studio/make", post(make).layer(DefaultBodyLimit::max(PICTURE_LIMIT)))
        .route("/api/studio/estimate", post(estimate).layer(DefaultBodyLimit::max(PICTURE_LIMIT)))
        .route("/api/studio/film", post(film).layer(DefaultBodyLimit::max(PICTURE_LIMIT)))
        .route("/api/studio/videos/{id}", get(video))
        .route("/api/studio/cancel/{id}", post(cancel))
        .route("/api/studio/bring", post(bring).layer(DefaultBodyLimit::max(PICTURE_LIMIT)))
        .route("/api/studio/pictures/{id}", get(picture).delete(delete_picture))
        .route("/api/studio/choose", post(choose))
        .route("/api/studio/models", post(save_model))
        .route("/api/studio/models/{id}", delete(remove_model))
        .route("/api/studio/projects", post(plan_project))
        .route("/api/studio/projects/{id}", post(direct).delete(delete_project))
        .route("/api/studio/sound", post(make_sound))
        .route("/api/studio/mix", post(mix))
        .route("/api/studio/sounds", post(bring_sound).layer(DefaultBodyLimit::max(SOUND_LIMIT)))
        .route("/api/studio/sounds/{id}", get(sound).delete(delete_sound))
        .route("/api/studio/sound-models", post(save_sound_model))
        .route("/api/studio/sound-models/{id}", delete(remove_sound_model))
}

async fn overview(State(s): Shared) -> Json<Value> {
    let mut shown = s.runtime.studio.overview();
    shown["projects"] = json!(s.runtime.director.all());
    Json(shown)
}

fn decode(data: &str) -> Result<Vec<u8>, String> {
    let b64 = data.split_once("base64,").map_or(data, |(_, rest)| rest).trim();
    base64::engine::general_purpose::STANDARD.decode(b64).map_err(|_| "the picture did not arrive whole".to_string())
}

fn bad(problem: String) -> Response {
    error(StatusCode::BAD_REQUEST, problem)
}

fn done(result: Result<(), String>) -> Response {
    result.map_or_else(bad, |()| Json(json!({"ok": true})).into_response())
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct MakeRequest {
    prompt: String,
    model: String,
    size: Option<u32>,
    shape: String,
    style: String,
    seed: Option<u64>,
    /// The picture to change.
    picture: String,
    whole: bool,
    /// A PNG, white where the picture may change.
    mask: String,
    /// A clip of this many seconds instead of a picture; `picture` is what it begins with.
    video: bool,
    seconds: Option<f64>,
}

fn read_mask(data: &str) -> Result<GrayImage, String> {
    let picture = library::read_picture(&decode(data)?)?;
    Ok(image::DynamicImage::ImageRgb8(picture).to_luma8())
}

fn order_of(request: MakeRequest) -> Result<Order, String> {
    let source = if request.picture.is_empty() {
        None
    } else {
        let place = if request.whole || request.video {
            Place::Whole
        } else if request.mask.is_empty() {
            Place::Found
        } else {
            Place::Marked(read_mask(&request.mask)?)
        };
        Some(Source { picture: request.picture, place })
    };
    Ok(Order {
        prompt: request.prompt, model: request.model, size: request.size, shape: request.shape,
        style: request.style, seed: request.seed, source, video: request.video, seconds: request.seconds,
    })
}

async fn make(State(s): Shared, Json(request): Json<MakeRequest>) -> Response {
    order_of(request).and_then(|order| s.runtime.studio.start(order)).map_or_else(bad, |job| Json(json!(job)).into_response())
}

/// How many seconds that order would take; null when nothing like it was made yet.
async fn estimate(State(s): Shared, Json(request): Json<MakeRequest>) -> Response {
    order_of(request).and_then(|order| s.runtime.studio.estimate(order)).map_or_else(bad, |time| Json(json!({"seconds": time})).into_response())
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct FilmRequest {
    title: String,
    parts: Vec<String>,
    seconds: Option<f64>,
    movement: String,
    fade: bool,
    shape: String,
    size: Option<u32>,
    /// An audio file in base64.
    sound: String,
}

async fn film(State(s): Shared, Json(request): Json<FilmRequest>) -> Response {
    let sound = match request.sound.as_str() {
        "" => None,
        data => match decode(data) {
            Ok(bytes) => Some(bytes),
            Err(_) => return bad("the sound did not arrive whole".into()),
        },
    };
    let order = FilmOrder {
        title: request.title, parts: request.parts, seconds: request.seconds, lengths: vec![], movement: request.movement,
        fade: request.fade, shape: request.shape, size: request.size, sound,
    };
    s.runtime.studio.start_film(order).map_or_else(bad, |job| Json(json!(job)).into_response())
}

/// The MP4, in parts when the player asks for one (to jump inside it).
async fn video(State(s): Shared, Path(id): Path<String>, request: Request) -> Response {
    in_parts(s.runtime.studio.library.video_file(&id), request, "no such picture").await
}

async fn in_parts(file: Option<PathBuf>, request: Request, gone: &str) -> Response {
    let Some(file) = file else { return error(StatusCode::NOT_FOUND, gone) };
    match ServeFile::new(file).try_call(request).await {
        Ok(answer) => answer.into_response(),
        Err(_) => error(StatusCode::NOT_FOUND, gone),
    }
}

async fn cancel(State(s): Shared, Path(id): Path<String>) -> Json<Value> {
    Json(json!({"stopped": s.runtime.studio.cancel(Some(&id))}))
}

#[derive(Deserialize)]
struct BringRequest {
    data: String,
}

async fn bring(State(s): Shared, Json(request): Json<BringRequest>) -> Response {
    let bytes = match decode(&request.data) {
        Ok(bytes) => bytes,
        Err(problem) => return bad(problem),
    };
    s.runtime.studio.bring(bytes).await.map_or_else(bad, |picture| Json(json!(picture)).into_response())
}

async fn picture(State(s): Shared, Path(id): Path<String>) -> Response {
    let Some(file) = s.runtime.studio.library.file(&id) else { return error(StatusCode::NOT_FOUND, "no such picture") };
    match tokio::fs::read(file).await {
        Ok(bytes) => ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "private, max-age=3600")], bytes).into_response(),
        Err(_) => error(StatusCode::NOT_FOUND, "no such picture"),
    }
}

async fn delete_picture(State(s): Shared, Path(id): Path<String>) -> Response {
    done(s.runtime.studio.library.remove(&id))
}

#[derive(Deserialize)]
struct ChooseRequest {
    work: Work,
    model: String,
}

async fn choose(State(s): Shared, Json(request): Json<ChooseRequest>) -> Response {
    let studio = &s.runtime.studio;
    let model = &request.model;
    done(match request.work {
        Work::Music | Work::Effect => studio.sound_models.choose(request.work, model).map(|_| ()),
        work => studio.models.choose(work, model).map(|_| ()),
    })
}

async fn save_model(State(s): Shared, Json(card): Json<Card>) -> Response {
    done(s.runtime.studio.models.save(card))
}

async fn remove_model(State(s): Shared, Path(id): Path<String>) -> Response {
    done(s.runtime.studio.models.remove(&id))
}

async fn save_sound_model(State(s): Shared, Json(card): Json<SoundCard>) -> Response {
    done(s.runtime.studio.sound_models.save(card))
}

async fn remove_sound_model(State(s): Shared, Path(id): Path<String>) -> Response {
    done(s.runtime.studio.sound_models.remove(&id))
}

#[derive(Deserialize)]
struct SoundRequest {
    work: Work,
    prompt: String,
    #[serde(default)]
    lyrics: String,
    seconds: Option<f64>,
    #[serde(default)]
    model: String,
    #[serde(default)]
    voice: String,
    seed: Option<u64>,
}

async fn make_sound(State(s): Shared, Json(request): Json<SoundRequest>) -> Response {
    let SoundRequest { work, prompt, lyrics, seconds, model, voice, seed } = request;
    let order = SoundOrder { work, prompt, lyrics, seconds, model, voice, seed };
    s.runtime.studio.start_sound(order).map_or_else(bad, |job| Json(json!(job)).into_response())
}

#[derive(Deserialize)]
struct MixRequest {
    video: String,
    tracks: Vec<TrackOrder>,
    #[serde(default)]
    keep: bool,
}

async fn mix(State(s): Shared, Json(request): Json<MixRequest>) -> Response {
    let order = MixOrder { video: request.video, tracks: request.tracks, keep: request.keep };
    s.runtime.studio.start_mix(order).map_or_else(bad, |job| Json(json!(job)).into_response())
}

#[derive(Deserialize)]
struct Named {
    #[serde(default)]
    name: String,
}

/// A sound or a video of yours: the file itself is the body.
async fn bring_sound(State(s): Shared, Query(named): Query<Named>, body: Bytes) -> Response {
    s.runtime.studio.bring_sound(body.to_vec(), &named.name).await.map_or_else(bad, |sound| Json(json!(sound)).into_response())
}

async fn sound(State(s): Shared, Path(id): Path<String>, request: Request) -> Response {
    in_parts(s.runtime.studio.sounds.file(&id), request, "no such sound").await
}

async fn delete_sound(State(s): Shared, Path(id): Path<String>) -> Response {
    done(s.runtime.studio.sounds.remove(&id))
}

#[derive(Deserialize)]
struct PlanRequest {
    task: String,
    #[serde(default)]
    quick: bool,
}

/// Plan a whole film. Nothing is made yet.
async fn plan_project(State(s): Shared, Json(request): Json<PlanRequest>) -> Response {
    s.runtime.director.plan(&request.task, request.quick).await.map_or_else(bad, |project| Json(json!(project)).into_response())
}

#[derive(Deserialize)]
struct DirectRequest {
    /// "start" | "stop" | "revise" | "redo"
    action: String,
    /// What should change, for the last two.
    #[serde(default)]
    wish: String,
    /// The shot to make anew; the first is 1.
    #[serde(default)]
    shot: usize,
}

async fn direct(State(s): Shared, Path(id): Path<String>, Json(request): Json<DirectRequest>) -> Response {
    let director = &s.runtime.director;
    let project = match request.action.as_str() {
        "start" => director.start(&id),
        "stop" => director.stop(&id),
        "revise" => director.revise(&id, &request.wish).await,
        "redo" => director.redo(&id, request.shot, &request.wish).await,
        other => Err(format!("unknown action {other:?}")),
    };
    project.map_or_else(bad, |project| Json(json!(project)).into_response())
}

async fn delete_project(State(s): Shared, Path(id): Path<String>) -> Response {
    done(s.runtime.director.remove(&id))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use image::{Rgb, RgbImage};

    use super::*;
    use crate::runtime::Runtime;

    #[tokio::test]
    async fn a_picture_is_made_changed_and_deleted_and_the_model_swapped() {
        let folder = tempfile::tempdir().unwrap();
        let runtime = Runtime::new(crate::studio::tests::settings(folder.path())).await.unwrap();
        let state = AppState {
            runtime: runtime.clone(),
            token: "key".into(),
            devices: Arc::new(crate::devices::DeviceKeys::new(folder.path())),
            allowed_hosts: vec!["127.0.0.1".into()],
            local: true,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/api/studio", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, super::super::router(state)).await });
        let client = reqwest::Client::new();
        let send = async |request: reqwest::RequestBuilder| {
            let answer = request.bearer_auth("key").send().await.unwrap();
            (answer.status().as_u16(), answer.json::<Value>().await.unwrap_or_default())
        };
        let newest = async |count: usize| {
            for _ in 0..200 {
                let pictures = runtime.studio.library.all();
                if pictures.len() == count {
                    return pictures[0].clone();
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("no picture: {:?}", runtime.studio.jobs());
        };

        assert_eq!(client.get(&base).send().await.unwrap().status().as_u16(), 401);
        assert_eq!(send(client.get(&base)).await.1["chosen"]["create"], "one");
        let make = || client.post(format!("{base}/make"));

        // A model that is swapped is the one that draws.
        let choice = json!({"work": "create", "model": "two"});
        assert_eq!(send(client.post(format!("{base}/choose")).json(&choice)).await.0, 200);
        assert_eq!(send(client.post(format!("{base}/choose")).json(&json!({"work": "edit", "model": "two"}))).await.0, 400);
        assert_eq!(send(make().json(&json!({"prompt": ""}))).await.0, 400);
        assert_eq!(send(make().json(&json!({"prompt": "a sea"}))).await.0, 200);
        let sea = newest(1).await;
        assert_eq!(sea.model, "two");

        // A painted change.
        let mask = RgbImage::from_fn(sea.width, sea.height, |x, y| Rgb([if x < 100 && y < 100 { 255 } else { 0 }; 3]));
        let mask = base64::engine::general_purpose::STANDARD.encode(library::png(&mask).unwrap());
        let change = json!({"prompt": "a boat", "picture": sea.id, "mask": format!("data:image/png;base64,{mask}")});
        assert_eq!(send(make().json(&change)).await.0, 200);
        let boat = newest(2).await;
        assert_eq!(boat.parent.as_ref(), Some(&sea.id));

        let file = client.get(format!("{base}/pictures/{}", boat.id)).bearer_auth("key").send().await.unwrap();
        assert_eq!(file.headers()["content-type"], "image/png");
        assert_eq!(send(make().json(&json!({"prompt": "x", "picture": boat.id, "mask": "?"}))).await.0, 400);
        assert_eq!(send(client.delete(format!("{base}/pictures/{}", boat.id))).await.0, 200);
        assert_eq!(send(client.get(format!("{base}/pictures/{}", boat.id))).await.0, 404);

        // A film of the picture, played from its middle.
        if crate::tools::exec::which("ffmpeg").is_some() {
            let film = json!({"parts": [sea.id], "seconds": 1, "movement": "in"});
            assert_eq!(send(client.post(format!("{base}/film")).json(&film)).await.0, 200);
            let film = newest(2).await;
            let part = client.get(format!("{base}/videos/{}", film.id)).bearer_auth("key").header("range", "bytes=4-7").send().await.unwrap();
            assert_eq!((part.status().as_u16(), part.headers()["content-type"].to_str().unwrap()), (206, "video/mp4"));
            assert_eq!(part.bytes().await.unwrap().as_ref(), b"ftyp");
            assert_eq!(client.get(format!("{base}/videos/{}", film.id)).send().await.unwrap().status().as_u16(), 401);
        }
        assert_eq!(send(client.get(format!("{base}/videos/{}", sea.id))).await.0, 404);
        assert_eq!(send(client.post(format!("{base}/film")).json(&json!({"parts": []}))).await.0, 400);
        let clip = json!({"prompt": "waves", "video": true, "seconds": 1});
        assert_eq!(send(client.post(format!("{base}/estimate")).json(&clip)).await, (200, json!({"seconds": null})));

        // A model of yours comes and goes.
        let card = json!({"id": "three", "name": "Three", "files": {"model": "two.gguf"}, "steps": 4, "cfg": 1.0, "size": 512});
        assert_eq!(send(client.post(format!("{base}/models")).json(&card)).await.0, 200);
        assert_eq!(send(client.delete(format!("{base}/models/three"))).await.0, 200);
        runtime.studio.close();
    }
}
