import { memory } from "@harborforclubs/client";
import type { Host } from "@harborforclubs/hooks";
import { AppState, Linking } from "react-native";

/**
 * The host of a phone app without any other package. Pages open in the phone's browser, the entry code is
 * kept only while the app runs, and a missing network shows when something is asked for. Give the provider
 * a host of your own to do more: `{ ...phone, keep: () => yourStore }`.
 */
export const phone: Host = {
  open: async (to) => void (await Linking.openURL(to)),
  here: () => "",
  // People come back to the screen they left, so there is nothing to carry.
  carry: () => undefined,
  carried: () => null,
  arrives: false,
  online: () => true,
  watch(tell) {
    const heard = AppState.addEventListener("change", (state) => state === "active" && tell());
    return () => heard.remove();
  },
  keep: memory,
};
