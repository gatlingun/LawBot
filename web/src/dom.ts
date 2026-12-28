type Child = Node | string | null | false | undefined;
type Props = Record<string, unknown>;

/** Builds an element. Strings always become text, never HTML, because document text is untrusted. */
export function h<K extends keyof HTMLElementTagNameMap>(tag: K, props: Props = {}, ...children: Child[]): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (v === undefined || v === null || v === false) continue;
    if (k.startsWith("on")) el.addEventListener(k.slice(2), v as EventListener);
    else if (k === "class") el.className = String(v);
    else if (k === "value") (el as unknown as HTMLInputElement).value = String(v);
    else el.setAttribute(k, v === true ? "" : String(v));
  }
  el.append(...children.filter((c): c is Node | string => c !== null && c !== false && c !== undefined));
  return el;
}

/** A modal dialog that closes on Escape and returns focus by itself. */
export function dialog(title: string, ...children: Child[]): HTMLDialogElement {
  const d = h("dialog", { "aria-label": title }, h("div", { class: "dialog-head" }, h("h2", {}, title), h("button", { class: "quiet", type: "button", onclick: () => d.close() }, "Close")), ...children);
  d.addEventListener("close", () => d.remove());
  document.body.append(d);
  d.showModal();
  return d;
}
