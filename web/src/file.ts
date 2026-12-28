import { useMutation } from "@tanstack/react-query";
import { sure } from "./api";
import { save } from "./pages/desk/common";
import { toast } from "./ui";

/** A file about people. Harbor may want a fresh sign in first, and then the file comes by itself. */
export const useFile = (get: Parameters<typeof sure<unknown>>[0], name: string) => useMutation({ mutationFn: () => sure(get), onSuccess: (file) => save(file as Blob, name), onError: (e) => toast(e.message) });
