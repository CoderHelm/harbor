import { type ChangeEvent, useRef, useState } from "react";
import api, { ask } from "../../api";
import { Button, Dialog, Failed, Tick, toast } from "../../ui";
import { useChange } from "./common";

/** Adds a file to somebody's record. `field` has to be on the page before `pick` is pressed. */
export function useAddFile(person: string) {
  const [adding, setAdding] = useState<File>();
  const file = useRef<HTMLInputElement>(null);
  const attach = useChange(({ f, hidden }: { f: File; hidden: boolean }, key) => ask(api.POST("/v1/people/{id}/attachments", { params: { path: { id: person }, query: { name: f.name, private: hidden } }, headers: { ...key, "content-type": f.type }, body: f as never, bodySerializer: (b: unknown) => b as BodyInit })), { fresh: ["papers"], done: () => { setAdding(undefined); toast("File added."); } });
  const took = (e: ChangeEvent<HTMLInputElement>) => { const f = e.target.files?.[0]; if (f) { attach.clear(); setAdding(f); } e.target.value = ""; };
  return {
    pick: () => file.current?.click(),
    field: <>
      <input ref={file} type="file" hidden accept="application/pdf,image/jpeg,image/png" onChange={took} aria-label="File to add" />
      {adding && (
        <Dialog title={`Add ${adding.name}`} onClose={() => setAdding(undefined)}>
          <form onSubmit={(e) => { e.preventDefault(); attach.go({ f: adding, hidden: new FormData(e.currentTarget).has("private") }); }}>
            <Tick label="Contains an ID or health information" name="private" />
            <p className="hint">Only staff who can see health information can open it, and each time is logged.</p>
            <p className="hint">Harbor does not scan files for viruses. Only add files you trust.</p>
            {attach.error && <Failed error={attach.error} />}
            <footer><Button onClick={() => setAdding(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={attach.busy}>Add file</Button></footer>
          </form>
        </Dialog>
      )}
    </>,
  };
}
