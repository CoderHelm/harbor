import { useQuery } from "@tanstack/react-query";
import api, { ask, type Schemas } from "./api";

export type Session = Schemas["Session"];

/** Who is signed in, and what they may do where. */
export const useSession = () => useQuery({ queryKey: ["session"], queryFn: () => ask(api.GET("/v1/session")), staleTime: 60_000 });

/** Whether a session may do any of these at any club. It only decides what is shown: the server checks everything again. */
export const may = (session: Session | undefined, any?: string[]) => !any || any.some((p) => session && p in session.permissions);
/** The same, for whoever is signed in. */
export const useMay = (...any: string[]) => may(useSession().data, any);
