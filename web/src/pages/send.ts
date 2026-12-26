import api, { ask, Failure, type Schemas } from "../api";
import { fetch } from "../release";

/** Sends files straight to storage and has them checked. `delivery` is for exports that come again and again. */
export async function send(files: File[], onPart: (done: number) => void, delivery?: Schemas["FeedDelivery"]) {
  const made = await ask(api.POST("/v1/imports", { body: { files: files.map((f) => ({ name: f.name, size: f.size })), delivery } }));
  let done = 0;
  for (const [n, file] of files.entries()) {
    const to = made.files[n]?.url;
    if (!to) throw new Failure("This import was started before. Send the files again.", 0);
    const url = new URL(to, window.location.origin);
    const own = url.origin === window.location.origin;
    // Straight to storage when Harbor runs on AWS. Nothing about the session goes along.
    const reply = await fetch(url, { method: "PUT", body: file, credentials: own ? "same-origin" : "omit", headers: own ? { "x-harbor-request": "1", "content-type": "application/octet-stream" } : {} }).catch(() => undefined);
    if (!reply?.ok) throw new Failure(`${file.name} did not arrive. Check your connection and send the files again.`, 0);
    onPart((done += file.size));
  }
  await ask(api.POST("/v1/imports/{id}/check", { params: { path: { id: made.id } } }));
  return made.id;
}
