import { keepPreviousData, useInfiniteQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import { type DragEvent, useEffect, useRef, useState } from "react";
import api, { ask, Failure, type Schemas } from "../../api";
import { fetch } from "../../release";
import { ago, many } from "../../format";
import { everywhere, useMay, useSession } from "../../session";
import { Area, Button, Dialog, Empty, Facts, Failed, Loading, More, Page, Search, SidePanel, toast } from "../../ui";
import { image } from "./data";
import "../content.css";

type Image = Schemas["ContentImageRow"];

const useImages = (search: string) =>
  useInfiniteQuery({
    queryKey: ["content-images", search], initialPageParam: undefined as string | undefined, placeholderData: keepPreviousData,
    queryFn: ({ pageParam }) => ask(api.GET("/v1/content/images", { params: { query: { search, after: pageParam } } })),
    getNextPageParam: (last) => last.next ?? undefined,
  });

/** A file name says something only when a person wrote it. */
const readable = (name: string) => { const words = name.replace(/\.[a-z0-9]+$/i, "").replace(/[-_]+/g, " ").trim(); return /\d{4}|^(img|dsc|image|photo)\b/i.test(words) ? "" : words.charAt(0).toUpperCase() + words.slice(1); };
const needsWords = "Describe the image in a few words.";

/** The chosen image, drawn from its own bytes: the page's rules let no other address be shown. */
function Drawn({ file }: { file: File }) {
  const at = useRef<HTMLCanvasElement>(null);
  const [drawn, setDrawn] = useState(false);
  useEffect(() => {
    let gone = false;
    setDrawn(false);
    // A file that is no image shows nothing here, and is refused when it is sent.
    createImageBitmap(file).then((image) => {
      const on = at.current;
      if (on && !gone) {
        const scale = Math.min(1, 1200 / Math.max(image.width, image.height));
        on.width = Math.max(1, Math.round(image.width * scale));
        on.height = Math.max(1, Math.round(image.height * scale));
        on.getContext("2d")?.drawImage(image, 0, 0, on.width, on.height);
        setDrawn(true);
      }
      image.close();
    }).catch(() => undefined);
    return () => { gone = true; };
  }, [file]);
  return <canvas ref={at} className="sending" hidden={!drawn} aria-hidden="true" />;
}

/** One image on its way in. What it shows is asked for before it is sent. */
function Send({ file, onClose, onDone }: { file: File; onClose: () => void; onDone: (image: Image) => void }) {
  const client = useQueryClient();
  const [alt, setAlt] = useState(readable(file.name));
  const [error, setError] = useState<string>();
  const send = useMutation({
    mutationFn: async () => {
      const made = await ask(api.POST("/v1/content/images", { body: { name: file.name, size: file.size, alt } }));
      if (!made.url) throw new Failure("This upload was already started. Add the image again.", 0);
      const reply = await fetch(made.url, { method: "PUT", body: file, headers: made.url.startsWith("/") ? { "x-harbor-request": "1" } : {} }).catch(() => undefined);
      if (!reply?.ok) throw new Failure("The upload failed. Check your connection and try again.", 0);
      return ask(api.POST("/v1/content/images/{id}/finish", { params: { path: { id: made.id } } }));
    },
    onSuccess: (done) => { void client.invalidateQueries({ queryKey: ["content-images"] }); onDone(done); },
  });
  return (
    <Dialog title="Add an image" onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (!alt.trim()) setError(needsWords); else send.mutate(); }}>
        <Drawn file={file} />
        <Area label="Description" rows={2} value={alt} maxLength={300} error={error} hint="Read aloud to people who can't see the image, and used in search." onChange={(e) => { setAlt(e.target.value); setError(undefined); }} />
        {send.error && <p className="wrong" role="alert">{send.error.message}</p>}
        <footer><Button onClick={onClose}>Cancel</Button><Button kind="main" type="submit" busy={send.isPending}>Add image</Button></footer>
      </form>
    </Dialog>
  );
}

const types = ["image/jpeg", "image/png", "image/webp", "image/gif"];
const megabytes = (bytes: number) => `${Math.floor(bytes / 1_000_000)} MB`;
const refuse = (file: File, largest?: number) => (!types.includes(file.type) ? "Harbor takes JPEG, PNG, WebP and GIF images." : largest && file.size > largest ? `This image is larger than ${megabytes(largest)}. Make it smaller and try again.` : undefined);

function useSending(largest: number | undefined, onDone: (image: Image) => void) {
  const input = useRef<HTMLInputElement>(null);
  const [file, setFile] = useState<File>();
  const [error, setError] = useState<string>();
  const [over, setOver] = useState(false);
  const take = (f: File | undefined) => { if (!f) return; const no = refuse(f, largest); setError(no); if (!no) setFile(f); };
  return {
    error, over, open: Boolean(file), choose: () => input.current?.click(),
    drop: { onDragOver: (e: DragEvent) => { e.preventDefault(); setOver(true); }, onDragLeave: () => setOver(false), onDrop: (e: DragEvent) => { e.preventDefault(); setOver(false); take(e.dataTransfer.files[0]); } },
    parts: <>
      <input ref={input} type="file" accept={types.join()} hidden aria-label="Image file" onChange={(e) => { take(e.target.files?.[0]); e.target.value = ""; }} />
      {file && <Send file={file} onClose={() => setFile(undefined)} onDone={(i) => { setFile(undefined); onDone(i); }} />}
    </>,
  };
}

/** Choosing an image while writing. */
export function ImagePicker({ onClose, onPick }: { onClose: () => void; onPick: (id: string) => void }) {
  const [search, setSearch] = useState("");
  const q = useImages(search);
  const sending = useSending(q.data?.pages[0]?.largest, (i) => onPick(i.id));
  const all = q.data?.pages.flatMap((p) => p.images) ?? [];
  // Sending takes the place of this window, so there is never one on top of another.
  if (sending.open) return sending.parts;
  return (
    <>
      <Dialog title="Choose an image" onClose={onClose} wide>
        <div className="search"><input type="search" aria-label="Search images" placeholder="Search images" value={search} onChange={(e) => setSearch(e.target.value)} /><Button onClick={sending.choose}>Add an image</Button></div>
        {sending.error && <p className="wrong" role="alert">{sending.error}</p>}
        {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : (
          <ul className={sending.over ? "pictures small aimed" : "pictures small"} {...sending.drop}>
            {all.map((i) => <li key={i.id}><button type="button" onClick={() => onPick(i.id)}><img src={image(i.id, 800)} alt={i.alt} loading="lazy" /></button></li>)}
          </ul>
        )}
        {q.data && !all.length && <p className="quiet">{search ? `No images match "${search}".` : "No images yet. Add the first one."}</p>}
        {q.hasNextPage && <More busy={q.isFetchingNextPage} load={() => q.fetchNextPage()} />}
      </Dialog>
      {sending.parts}
    </>
  );
}

export function Images() {
  const [search, setSearch] = useState("");
  const [open, setOpen] = useState<Image>();
  const q = useImages(search);
  const largest = q.data?.pages[0]?.largest;
  const sending = useSending(largest, (i) => { setOpen(i); toast("Image added."); });
  const all = q.data?.pages.flatMap((p) => p.images) ?? [];
  const writes = useMay("content.write");
  const add = writes && <Button kind="main" onClick={sending.choose}>Add an image</Button>;
  const none = q.data && !all.length && !search;
  return (
    <Page title="Images" about={writes ? `JPEG, PNG, WebP or GIF${largest ? `, up to ${megabytes(largest)}` : ""}. Drop one anywhere on this page.` : "What your plans show."} actions={!none && add}>
      <div {...(writes ? sending.drop : {})} className={sending.over ? "library aimed" : "library"}>
        {!none && <Search label="Search images" hint="Search images" value={search} onChange={setSearch} />}
        {sending.error && <p className="wrong" role="alert">{sending.error}</p>}
        {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={5} /> : !all.length ? <Empty title={search ? `No images match "${search}"` : "No images yet"} action={search ? <Button onClick={() => setSearch("")}>Show all images</Button> : add} /> : (
          <ul className="pictures">
            {all.map((i) => <li key={i.id}><button type="button" aria-current={open?.id === i.id || undefined} onClick={() => setOpen(i)}><img src={image(i.id, 800)} alt="" loading="lazy" /><span>{i.alt}</span></button></li>)}
          </ul>
        )}
        {q.hasNextPage && <More busy={q.isFetchingNextPage} load={() => q.fetchNextPage()} />}
      </div>
      {open && <Details key={open.id} image={open} onClose={() => setOpen(undefined)} />}
      {sending.parts}
    </Page>
  );
}

function Details({ image: i, onClose }: { image: Image; onClose: () => void }) {
  const client = useQueryClient();
  const mayChange = everywhere(useSession().data, "content.write");
  const [now, setNow] = useState(i);
  const [alt, setAlt] = useState(i.alt);
  const [error, setError] = useState<string>();
  const save = useMutation({
    mutationFn: () => ask(api.PATCH("/v1/content/images/{id}", { params: { path: { id: i.id }, header: { "If-Match": `"${now.version}"` } }, body: { alt } })),
    onSuccess: (done) => { setNow(done); setAlt(done.alt); toast("Saved."); void client.invalidateQueries({ queryKey: ["content-images"] }); },
    onError: (e) => setError(e.message),
  });
  const go = () => { if (alt.trim()) save.mutate(); else setError(needsWords); };
  return (
    <SidePanel title="Image" about={now.name} onClose={onClose} foot={alt !== now.alt && <Button kind="main" busy={save.isPending} onClick={go}>Save</Button>}>
      <img className="large-image" src={image(i.id, 1600)} alt={now.alt} />
      {mayChange ? (
        <form onSubmit={(e) => { e.preventDefault(); go(); }}>
          <Area label="Description" rows={2} value={alt} maxLength={300} error={error} hint="Updates everywhere this image is used." onChange={(e) => { setAlt(e.target.value); setError(undefined); }} />
        </form>
      ) : <p>{now.alt}</p>}
      <Facts rows={[["Used in", [now.used ? many(now.used, "place") : "", ...now.shown_by].filter(Boolean).join(", ") || "Nothing yet"], ["Added", `${ago(now.created_at)}${now.added_by ? ` by ${now.added_by}` : ""}`], ["Size", `${now.width} by ${now.height}`]]} />
    </SidePanel>
  );
}
