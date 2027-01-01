import type { Reply } from "../../api";
import { useFile } from "../../file";
import { TextButton } from "../../ui";

/** Saves a file that names people. Harbor may want a fresh sign in before it hands one out, which a plain link could not ask for. */
export function GetFile({ name, get, children }: { name: string; get: () => Promise<Reply<Blob>>; children: string }) {
  const save = useFile(get, name);
  return <TextButton disabled={save.isPending} onClick={() => save.mutate()}>{children}</TextButton>;
}
