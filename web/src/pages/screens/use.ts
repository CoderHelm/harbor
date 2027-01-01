import { useQuery } from "@tanstack/react-query";
import { useEffect } from "react";
import api, { ask } from "../../api";
import { chooseSounds } from "../desk/sound";
import { plain } from "./look";

/** What this club chose. An open screen takes a change over by itself. */
export function useScreens(club: string) {
  const { data, error } = useQuery({ queryKey: ["screen", club], staleTime: 240_000, refetchInterval: 240_000, refetchIntervalInBackground: true, queryFn: () => ask(api.GET("/v1/desk/screen", { params: { query: { club_id: club } } })) });
  const screens = data?.screens ?? plain;
  useEffect(() => chooseSounds(screens.sounds), [screens]);
  // Harbor's own words do for as long as it cannot be asked.
  return { screens, lengths: data?.card_lengths, known: Boolean(data ?? error) };
}
