// The one script on the sign-in pages: it hands a passkey from the browser to the form it is in.
const read = (text) => Uint8Array.from(atob(text.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));
const write = (bytes) => btoa(String.fromCharCode(...new Uint8Array(bytes))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=/g, "");
const known = (list) => (list || []).map((one) => ({ ...one, id: read(one.id) }));

for (const form of document.querySelectorAll("form[data-passkey]")) {
  const isNew = form.dataset.passkey === "new";
  const button = form.querySelector("button");
  const trouble = form.querySelector("[data-trouble]");
  let waiting;

  const ask = async () => {
    const body = new URLSearchParams(new FormData(form));
    const answer = await fetch(form.dataset.ask, { method: "POST", body });
    if (!answer.ok) throw new Error("ask");
    const options = await answer.json();
    options.challenge = read(options.challenge);
    if (isNew) return { ...options, user: { ...options.user, id: read(options.user.id) }, excludeCredentials: known(options.excludeCredentials) };
    return { ...options, allowCredentials: known(options.allowCredentials) };
  };

  const send = (found) => {
    const { response } = found;
    const answer = { clientDataJSON: write(response.clientDataJSON) };
    if (isNew) {
      answer.attestationObject = write(response.attestationObject);
      answer.transports = response.getTransports?.() ?? [];
    } else {
      answer.authenticatorData = write(response.authenticatorData);
      answer.signature = write(response.signature);
      answer.userHandle = response.userHandle ? write(response.userHandle) : null;
    }
    form.elements.credential.value = JSON.stringify({ id: found.id, rawId: write(found.rawId), type: found.type, extensions: {}, response: answer });
    form.submit();
  };

  if (!window.PublicKeyCredential) {
    document.querySelector("form[data-without-passkey]")?.submit();
    continue;
  }
  form.hidden = false;
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    waiting?.abort();
    button.disabled = true;
    trouble.hidden = true;
    try {
      const publicKey = await ask();
      send(await (isNew ? navigator.credentials.create({ publicKey }) : navigator.credentials.get({ publicKey })));
    } catch {
      trouble.hidden = false;
      button.disabled = false;
    }
  });

  // Offers a passkey in the list of the email field, where the browser can.
  if (!isNew && (await PublicKeyCredential.isConditionalMediationAvailable?.())) {
    // Harbor's question is good for five minutes, and this page may stay open for longer.
    const again = new Error("again");
    const offer = async () => {
      waiting = new AbortController();
      const { signal } = waiting;
      const timer = setTimeout((one) => one.abort(again), 240_000, waiting);
      try {
        const publicKey = await ask();
        send(await navigator.credentials.get({ publicKey, mediation: "conditional", signal }));
      } catch (why) {
        if (why === again) offer();
      } finally {
        clearTimeout(timer);
      }
    };
    offer();
  }
}
