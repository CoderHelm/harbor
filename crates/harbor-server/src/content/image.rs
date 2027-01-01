//! Images: looked at by what they hold and not by their name, turned the right way up, and made
//! into web sizes. What a camera wrote into the file, such as where it was, does not come along.

use std::io::Cursor;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, imageops::FilterType};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::FromRow;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, Secret, audit, event};
use crate::error::{Error, Problem, Result, Sent};
use crate::files::Upload;

pub const MAX_IMAGE: usize = 15_000_000;
/// The longest side, and all of it: about what a good phone takes.
const MAX_SIDE: u32 = 12_000;
const MAX_POINTS: u64 = 50_000_000;
const WIDTHS: [u32; 3] = [320, 800, 1600];
/// The longest side of a person's photo.
const PORTRAIT: u32 = 1000;
/// A function on AWS cannot answer with more than six million bytes, and they grow by a third on the way.
const MAX_ANSWER: usize = 3_500_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[schema(as = ContentSize)]
pub struct Size {
    pub width: u32,
    pub height: u32,
    #[serde(rename = "type")]
    pub kind: String,
}

struct Made {
    width: u32,
    height: u32,
    sizes: Vec<(Size, Vec<u8>)>,
}

/// An image the right way up, without anything else that was in the file, or why it cannot be used.
fn unpacked(bytes: &[u8]) -> std::result::Result<DynamicImage, String> {
    let odd = || "This is not an image Harbor can use. Send a JPEG, PNG, WebP or GIF.".to_string();
    let format = image::guess_format(bytes).map_err(|_| odd())?;
    if !matches!(format, ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Gif) {
        return Err(odd());
    }
    let mut limits = Limits::default();
    (limits.max_image_width, limits.max_image_height, limits.max_alloc) = (Some(MAX_SIDE), Some(MAX_SIDE), Some(400_000_000));
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|_| "This image is damaged or larger than 12,000 pixels on a side.".to_string())?;
    // The size comes first, so a small file that claims to be enormous is never unpacked.
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_POINTS {
        return Err("This image has more than 50 million pixels. Send a smaller one.".into());
    }
    let turned = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut full = DynamicImage::from_decoder(decoder).map_err(|_| "This image is damaged. Try saving it again.".to_string())?;
    full.apply_orientation(turned);
    Ok(full)
}

fn see_through(image: &DynamicImage) -> bool {
    image.color().has_alpha() && image.to_rgba8().pixels().any(|p| p.0[3] < 255)
}

/// Written from its points alone, so nothing else comes along.
fn packed(image: &DynamicImage, clear: bool) -> std::result::Result<(Vec<u8>, &'static str), String> {
    let mut out = Vec::new();
    if clear {
        image.write_to(&mut Cursor::new(&mut out), ImageFormat::Png).map_err(|e| e.to_string())?;
        return Ok((out, "image/png"));
    }
    JpegEncoder::new_with_quality(&mut out, 82).encode_image(&image.to_rgb8()).map_err(|e| e.to_string())?;
    Ok((out, "image/jpeg"))
}

/// The photo of a person as Harbor keeps it, and its kind: written again, so where and when it was taken stays out.
fn portrait_of(bytes: &[u8]) -> std::result::Result<(Vec<u8>, &'static str), String> {
    let mut photo = unpacked(bytes)?;
    if photo.width().max(photo.height()) > PORTRAIT {
        photo = photo.resize(PORTRAIT, PORTRAIT, FilterType::Lanczos3);
    }
    packed(&photo, see_through(&photo))
}

/// Every photo of a person goes through here before it is kept.
pub(crate) async fn portrait(bytes: Bytes) -> Result<(Vec<u8>, &'static str)> {
    tokio::task::spawn_blocking(move || portrait_of(&bytes)).await.map_err(|e| Error::Broken(e.into()))?.map_err(|m| Error::invalid("photo", m))
}

/// The web sizes of an image, or why it cannot be used.
fn make(bytes: &[u8]) -> std::result::Result<Made, String> {
    let mut full = unpacked(bytes)?;
    let clear = see_through(&full);
    let (width, height) = (full.width(), full.height());
    let mut wanted: Vec<u32> = WIDTHS.iter().copied().filter(|n| *n < width).collect();
    wanted.push(width.min(WIDTHS[WIDTHS.len() - 1]));
    wanted.dedup();
    let mut sizes = Vec::with_capacity(wanted.len());
    // The widest first, and each smaller one from the one before: a big photo is gone through once and not three times.
    for mut to in wanted.into_iter().rev() {
        // The one before had to be made smaller than this to be light enough.
        if to > full.width() {
            continue;
        }
        loop {
            // Never without height, however wide it is.
            let high = ((u64::from(height) * u64::from(to) + u64::from(width) / 2) / u64::from(width)).max(1) as u32;
            if to < full.width() {
                full = full.resize_exact(to, high, FilterType::Lanczos3);
            }
            let (out, kind) = packed(&full, clear)?;
            if out.len() <= MAX_ANSWER || to < 200 {
                sizes.push((Size { width: to, height: high, kind: kind.into() }, out));
                break;
            }
            to = to * 3 / 4;
        }
    }
    sizes.reverse();
    Ok(Made { width, height, sizes })
}

#[derive(Serialize, FromRow, ToSchema)]
#[schema(as = ContentImageRow)]
pub struct ImageRow {
    pub id: Uuid,
    pub name: String,
    /// What it shows, for people who cannot see it.
    pub alt: String,
    pub width: Option<i32>,
    pub height: Option<i32>,
    #[sqlx(json)]
    pub sizes: Vec<Size>,
    pub added_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub version: i32,
    /// How many records show it, drafts included.
    pub used: i64,
    /// What else shows it: a page of the settings, or an activity by its name.
    pub shown_by: Vec<String>,
}

const ROW: &str = "SELECT m.id, m.name, m.alt, m.width, m.height, m.sizes, m.added_by ->> 'name' AS added_by, m.created_at, m.version,
   (SELECT count(*) FROM (SELECT item_id FROM catalog.draft WHERE body::text LIKE '%' || m.id || '%' UNION
      SELECT v.item_id FROM (SELECT DISTINCT ON (item_id) item_id, body, retires FROM catalog.standing_version ORDER BY item_id, number DESC) v WHERE NOT v.retires AND v.body::text LIKE '%' || m.id || '%') u) AS used,
   ARRAY(SELECT 'How members see the club' WHERE EXISTS (SELECT 1 FROM members.look l WHERE m.id::text IN (l.settings ->> 'logo', l.settings ->> 'picture'))
      UNION ALL SELECT 'Check-in screens' WHERE EXISTS (SELECT 1 FROM access.check_in_screens s WHERE s.settings ->> 'logo' = m.id::text)
      UNION ALL (SELECT a.name FROM bookings.activity a WHERE a.member_image_id = m.id AND a.state = 'offered' ORDER BY lower(a.name))) AS shown_by
 FROM catalog.image m";

#[derive(Serialize, ToSchema)]
#[schema(as = ContentImagePage)]
pub struct ImagePage {
    pub images: Vec<ImageRow>,
    pub next: Option<Uuid>,
    /// The most bytes an image can have when it is added.
    pub largest: i64,
}

fn largest(app: &App) -> i64 {
    if app.place.is_some() { crate::hosted::IMAGE_BYTES } else { MAX_IMAGE as i64 }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FindImages {
    /// Part of the name or of what it shows.
    pub search: Option<String>,
    pub after: Option<Uuid>,
    pub limit: Option<i64>,
}

/// The image library, newest first.
#[utoipa::path(get, path = "/v1/content/images", operation_id = "listImages", tag = "Content", params(FindImages), responses((status = 200, body = ImagePage)))]
pub async fn images(State(app): State<App>, caller: Caller, Query(q): Query<FindImages>) -> Result<Json<ImagePage>> {
    super::drafts(&caller)?;
    let limit = q.limit.unwrap_or(60).clamp(1, 200);
    let sql = format!(
        "{ROW} WHERE m.state = 'ready' AND strpos(lower(m.name || ' ' || m.alt), lower($1)) > 0
           AND ($2::uuid IS NULL OR (m.created_at, m.id) < (SELECT created_at, id FROM catalog.image WHERE id = $2)) ORDER BY m.created_at DESC, m.id DESC LIMIT $3"
    );
    let mut images: Vec<ImageRow> =
        sqlx::query_as(crate::db::fixed(sql)).bind(q.search.as_deref().unwrap_or_default().trim()).bind(q.after).bind(limit + 1).fetch_all(&app.pool).await?;
    let more = images.len() as i64 > limit;
    images.truncate(limit as usize);
    Ok(Json(ImagePage { next: images.last().filter(|_| more).map(|i| i.id), images, largest: largest(&app) }))
}

#[derive(Serialize, Deserialize, ToSchema)]
#[schema(as = ContentNewImage)]
pub struct NewImage {
    pub name: String,
    pub size: i64,
    /// What it shows, for people who cannot see it. Needed.
    pub alt: String,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentSending)]
pub struct Sending {
    pub id: Uuid,
    /// Send the file here with PUT. None when the request is repeated: announce the image again then.
    pub url: Option<Secret>,
}

fn alt(text: &str) -> Result<&str> {
    match text.trim() {
        "" => Err(Error::invalid("alt", "Say what the image shows, for people who cannot see it.")),
        t if t.chars().count() > 300 => Err(Error::invalid("alt", "This is longer than 300 characters.")),
        t => Ok(t),
    }
}

/// Announce an image. PUT the file to the address in the answer, then finish it.
#[utoipa::path(post, path = "/v1/content/images", operation_id = "addImage", tag = "Content", request_body = NewImage,
    responses((status = 201, body = Sending), (status = 422, body = Problem)))]
pub async fn add_image(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewImage>) -> Result<Answer> {
    caller.need_any(&["content.write"])?;
    let Json(body) = body?;
    let alt = alt(&body.alt)?;
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(Error::invalid("name", "The file needs a name of up to 200 characters."));
    }
    let most = largest(&app);
    if body.size <= 0 || body.size > most {
        return Err(Error::invalid("size", format!("An image can be up to {} MB.", most / 1_000_000)));
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, "POST /v1/content/images").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    if let Some(place) = &app.place {
        place.allow_image(&mut change.tx).await?;
    }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO catalog.image (id, name, alt, state, size_bytes, added_by) VALUES ($1, $2, $3, 'waiting', $4, $5)")
        .bind(id)
        .bind(name)
        .bind(alt)
        .bind(body.size)
        .bind(json!(super::who(&caller.actor())))
        .execute(&mut *change.tx)
        .await?;
    let url = match app.files.upload(&incoming(id), body.size).await? {
        Upload::Url(url) => url,
        Upload::Here => format!("/v1/content/images/{id}/file"),
    };
    let answer = Answer::new(StatusCode::CREATED, 1, &Sending { id, url: Some(Secret(url)) })?;
    change.finish(&app, answer).await
}

/// Among what is sent for an import, which goes by itself after some days when nobody finishes it.
fn incoming(id: Uuid) -> String {
    format!("imports/images/{id}")
}

fn kept(id: Uuid, width: u32) -> String {
    format!("images/{id}/{width}")
}

/// Takes the file on a local server.
pub async fn receive_image(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, bytes: Bytes) -> Result<StatusCode> {
    caller.need_any(&["content.write"])?;
    let size: Option<i64> =
        sqlx::query_scalar("SELECT size_bytes FROM catalog.image WHERE id = $1 AND state = 'waiting'").bind(id).fetch_optional(&app.pool).await?;
    let size = size.ok_or_else(|| Error::not_found("image waiting"))?;
    if size != bytes.len() as i64 {
        return Err(Error::invalid("size", "The file is not the size that was announced. Send it again."));
    }
    if !matches!(app.files.upload(&incoming(id), size).await?, Upload::Here) {
        return Err(Error::not_found("page"));
    }
    app.files.put(&incoming(id), bytes.to_vec()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The only size of a photograph that is part of the program.
pub(super) fn whole(jpeg: &[u8]) -> Result<Size> {
    let (width, height) = ImageReader::with_format(Cursor::new(jpeg), ImageFormat::Jpeg).into_dimensions().map_err(|e| Error::Broken(e.into()))?;
    Ok(Size { width, height, kind: "image/jpeg".into() })
}

/// Look at the file that was sent and make its web sizes. Doing it twice changes nothing.
#[utoipa::path(post, path = "/v1/content/images/{id}/finish", operation_id = "finishImage", tag = "Content", params(("id" = Uuid, Path)),
    responses((status = 200, body = ImageRow), (status = 422, body = Problem)))]
pub async fn finish_image(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<ImageRow>> {
    caller.need_any(&["content.write"])?;
    let state: Option<(String, String)> = sqlx::query_as("SELECT state, name FROM catalog.image WHERE id = $1").bind(id).fetch_optional(&app.pool).await?;
    let (state, name) = state.ok_or_else(|| Error::not_found("image"))?;
    if state == "waiting" {
        let bytes = app.files.get(&incoming(id)).await?.ok_or_else(|| Error::conflict("The file did not arrive. Send it again."))?;
        if bytes.len() > MAX_IMAGE {
            return Err(Error::invalid("size", "An image can be up to 15 MB."));
        }
        // All processor work, so it is kept off the request threads.
        let made = tokio::task::spawn_blocking(move || make(&bytes)).await.map_err(|e| Error::Broken(e.into()))?.map_err(|m| Error::invalid("file", m))?;
        for (size, bytes) in &made.sizes {
            app.files.put(&kept(id, size.width), bytes.clone()).await?;
        }
        let sizes: Vec<&Size> = made.sizes.iter().map(|s| &s.0).collect();
        let mut tx = app.pool.begin().await?;
        let first = sqlx::query(
            "UPDATE catalog.image SET state = 'ready', width = $2, height = $3, sizes = $4, updated_at = now() WHERE id = $1 AND state = 'waiting'",
        )
        .bind(id)
        .bind(made.width as i32)
        .bind(made.height as i32)
        .bind(json!(sizes))
        .execute(&mut *tx)
        .await?;
        if first.rows_affected() > 0 {
            audit(&mut tx, &caller.actor(), "image.added", ("image", id), None, None, Some(json!({ "title": name }))).await?;
            event(&mut tx, &caller.actor(), "image.added", ("image", id), 1, json!({})).await?;
        }
        tx.commit().await?;
        app.files.remove(&incoming(id)).await?;
        app.publish().await;
    }
    Ok(Json(one(&app, id).await?))
}

async fn one(app: &App, id: Uuid) -> Result<ImageRow> {
    sqlx::query_as(crate::db::fixed(format!("{ROW} WHERE m.id = $1"))).bind(id).fetch_optional(&app.pool).await?.ok_or_else(|| Error::not_found("image"))
}

#[derive(Serialize, Deserialize, ToSchema)]
#[schema(as = ContentImageChange)]
pub struct ImageChange {
    pub alt: String,
}

/// Say better what an image shows. It is used wherever the image is, at once.
#[utoipa::path(patch, path = "/v1/content/images/{id}", operation_id = "changeImage", tag = "Content", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = ImageChange,
    responses((status = 200, body = ImageRow), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change_image(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<ImageChange>) -> Result<Answer> {
    caller.need("content.write")?;
    let Json(body) = body?;
    let expected = change::expected_version(&headers)?;
    let alt = alt(&body.alt)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PATCH /v1/content/images/{id} {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let before: Option<(String, i32)> =
        sqlx::query_as("SELECT alt, version FROM catalog.image WHERE id = $1 FOR UPDATE").bind(id).fetch_optional(&mut **tx).await?;
    let (was, version) = before.ok_or_else(|| Error::not_found("image"))?;
    if version != expected {
        return Err(Error::stale());
    }
    sqlx::query("UPDATE catalog.image SET alt = $2, version = version + 1, updated_at = now() WHERE id = $1").bind(id).bind(alt).execute(&mut **tx).await?;
    audit(tx, &caller.actor(), "image.described", ("image", id), None, Some(json!({ "alt": was })), Some(json!({ "alt": alt }))).await?;
    event(tx, &caller.actor(), "image.described", ("image", id), expected + 1, json!({})).await?;
    let row: ImageRow = sqlx::query_as(crate::db::fixed(format!("{ROW} WHERE m.id = $1"))).bind(id).fetch_one(&mut **tx).await?;
    let answer = Answer::new(StatusCode::OK, expected + 1, &row)?;
    change.finish(&app, answer).await
}

/// The kept size that is at least this wide, or the widest.
pub(crate) async fn picture(app: &App, id: Uuid, width: u32, keep: &'static str) -> Result<Response> {
    let sizes: Option<Value> =
        sqlx::query_scalar("SELECT sizes FROM catalog.image WHERE id = $1 AND state = 'ready'").bind(id).fetch_optional(&app.pool).await?;
    let sizes: Vec<Size> = serde_json::from_value(sizes.ok_or_else(|| Error::not_found("image"))?)?;
    let best =
        sizes.iter().filter(|s| s.width >= width).min_by_key(|s| s.width).or(sizes.iter().max_by_key(|s| s.width)).ok_or_else(|| Error::not_found("image"))?;
    let bytes = match super::photos::read(id) {
        Some(photo) => photo.to_vec(),
        None => app.files.get(&kept(id, best.width)).await?.ok_or_else(|| Error::not_found("image"))?,
    };
    Ok(([(header::CONTENT_TYPE, best.kind.as_str()), (header::CACHE_CONTROL, keep)], bytes).into_response())
}

/// An image at least this many pixels wide, or its widest.
#[utoipa::path(get, path = "/v1/content/images/{id}/{width}", operation_id = "readImage", tag = "Content", params(("id" = Uuid, Path), ("width" = u32, Path)),
    responses((status = 200, description = "The image", content_type = "image/jpeg"), (status = 404, body = Problem)))]
pub async fn read_image(State(app): State<App>, caller: Caller, Path((id, width)): Path<(Uuid, u32)>) -> Result<Response> {
    super::drafts(&caller)?;
    picture(&app, id, width, "private, max-age=31536000, immutable").await
}

/// An image that something published shows. Open to anyone, so a website can point at it.
#[utoipa::path(get, path = "/v1/published/images/{id}/{width}", operation_id = "readPublishedImage", tag = "Published", security(()), params(("id" = Uuid, Path), ("width" = u32, Path)),
    responses((status = 200, description = "The image", content_type = "image/jpeg"), (status = 404, body = Problem)))]
pub async fn published_image(State(app): State<App>, Path((id, width)): Path<(Uuid, u32)>) -> Result<Response> {
    // Out for everyone once its version has started, and not a day before.
    let out: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM catalog.standing_version v JOIN catalog.kind k ON k.code = v.kind WHERE (k.definition ->> 'public')::boolean AND v.body::text LIKE '%' || $1::text || '%'
           AND (v.starts_on IS NULL OR v.starts_on <= (SELECT max(platform.local(now(), zone_moments, zone_offsets)::date) FROM platform.club)))",
    )
    .bind(id)
    .fetch_one(&app.pool)
    .await?;
    if !out {
        return Err(Error::not_found("image"));
    }
    picture(&app, id, width, "public, max-age=31536000, immutable").await
}

#[cfg(test)]
mod tests {
    use image::{ImageEncoder, Rgb, RgbImage, Rgba, RgbaImage};

    use super::*;

    fn bytes(image: DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut out = Vec::new();
        image.write_to(&mut Cursor::new(&mut out), format).unwrap();
        out
    }

    #[test]
    fn a_photo_is_made_into_each_smaller_size() {
        let made = make(&bytes(RgbImage::from_pixel(2000, 1000, Rgb([10, 90, 90])).into(), ImageFormat::Jpeg)).unwrap();
        assert_eq!((made.width, made.height), (2000, 1000));
        assert_eq!(made.sizes.iter().map(|(s, _)| (s.width, s.height)).collect::<Vec<_>>(), [(320, 160), (800, 400), (1600, 800)]);
        for (s, b) in &made.sizes {
            let back = image::load_from_memory_with_format(b, ImageFormat::Jpeg).unwrap();
            assert_eq!((back.width(), back.height()), (s.width, s.height));
        }
    }

    #[test]
    fn a_small_image_is_not_blown_up_and_clear_parts_stay_clear() {
        let made = make(&bytes(RgbaImage::from_pixel(100, 60, Rgba([0, 0, 0, 0])).into(), ImageFormat::Png)).unwrap();
        assert_eq!(made.sizes.len(), 1);
        assert_eq!((made.sizes[0].0.width, made.sizes[0].0.kind.as_str()), (100, "image/png"));
        // Nothing clear in it, so it is kept as a photo.
        let solid = make(&bytes(RgbaImage::from_pixel(100, 60, Rgba([9, 9, 9, 255])).into(), ImageFormat::Png)).unwrap();
        assert_eq!(solid.sizes[0].0.kind, "image/jpeg");
    }

    #[test]
    fn a_photo_of_a_person_keeps_no_place_and_stands_upright() {
        // 1200 by 600, red at the left, with a note to turn it a quarter to the right.
        let lying = RgbImage::from_fn(1200, 600, |x, _| if x < 600 { Rgb([220, 20, 20]) } else { Rgb([20, 20, 220]) });
        // A phone writes this: the turn (0x0112 is 6), the model, and a table with where it was taken.
        let mut said =
            b"MM\0*\0\0\0\x08\0\x03\x01\x10\0\x02\0\0\0\x0c\0\0\0\x32\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\x88\x25\0\x04\0\0\0\x01\0\0\0\x3e\0\0\0\0".to_vec();
        said.extend(b"Example One\0");
        said.extend(b"\0\x01\0\x01\0\x02\0\0\0\x02N\0\0\0\0\0\0\0");
        for format in [ImageFormat::Jpeg, ImageFormat::Png, ImageFormat::WebP] {
            let mut photo = Vec::new();
            let points = lying.as_raw();
            macro_rules! with_place {
                ($encoder:expr) => {{
                    let mut encoder = $encoder;
                    encoder.set_exif_metadata(said.clone()).unwrap();
                    encoder.write_image(points, 1200, 600, image::ExtendedColorType::Rgb8).unwrap();
                }};
            }
            match format {
                ImageFormat::Jpeg => with_place!(JpegEncoder::new(&mut photo)),
                ImageFormat::Png => with_place!(image::codecs::png::PngEncoder::new(&mut photo)),
                _ => with_place!(image::codecs::webp::WebPEncoder::new_lossless(&mut photo)),
            }
            let has = |bytes: &[u8]| bytes.windows(11).any(|w| w == b"Example One");
            assert!(has(&photo), "{format:?}");
            let (kept, kind) = portrait_of(&photo).unwrap();
            assert_eq!((has(&kept), kind), (false, "image/jpeg"), "{format:?}");
            let mut decoder = ImageReader::with_format(Cursor::new(&kept), ImageFormat::Jpeg).into_decoder().unwrap();
            assert_eq!((decoder.exif_metadata().unwrap(), decoder.xmp_metadata().unwrap()), (None, None), "{format:?}");
            let back = DynamicImage::from_decoder(decoder).unwrap().to_rgb8();
            assert_eq!(back.dimensions(), (500, 1000), "{format:?}");
            assert!(back.get_pixel(250, 100).0[0] > 150 && back.get_pixel(250, 900).0[2] > 150, "{format:?}");
        }
        // A small one stays as small as it is.
        let small = portrait_of(&bytes(RgbImage::new(40, 30).into(), ImageFormat::Png)).unwrap().0;
        assert_eq!(image::load_from_memory(&small).unwrap().width(), 40);
        assert!(portrait_of(&[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3]).is_err());
    }

    #[test]
    fn what_is_not_an_image_is_refused_whatever_it_is_called() {
        for bad in [&b"<svg xmlns='http://www.w3.org/2000/svg' onload='x'/>"[..], b"%PDF-1.7", b"", b"<html>", b"GIF89a"] {
            assert!(make(bad).is_err());
        }
        let mut cut = bytes(RgbImage::new(64, 64).into(), ImageFormat::Png);
        cut.truncate(60);
        assert!(make(&cut).is_err());
        // Says it is 100,000 by 100,000 points in a few bytes.
        let mut vast = bytes(RgbImage::new(1, 1).into(), ImageFormat::Png);
        vast[16..20].copy_from_slice(&100_000u32.to_be_bytes());
        vast[20..24].copy_from_slice(&100_000u32.to_be_bytes());
        assert!(make(&vast).is_err());
    }
}
