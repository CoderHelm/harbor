import { useMutation } from "@tanstack/react-query";
import { type Reply, sure } from "../../api";
import { TextButton, toast } from "../../ui";

/** Saves a file that names people. Harbor may want a fresh sign in before it hands one out, which a plain link could not ask for. */
export function GetFile({ name, get, children }: { name: string; get: () => Promise<Reply<Blob>>; children: string }) {
  const save = useMutation({
    mutationFn: () => sure(get),
    onSuccess: (file) => {
      const a = document.createElement("a");
      a.href = URL.createObjectURL(file);
      a.download = name;
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 1000);
    },
    onError: (e) => toast(e.message),
  });
  return <TextButton disabled={save.isPending} onClick={() => save.mutate()}>{children}</TextButton>;
}
