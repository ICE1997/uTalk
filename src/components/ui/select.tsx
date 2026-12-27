import { createElement, type ComponentPropsWithoutRef } from "react";

// Native selects keep their form, focus and keyboard behavior on older WebView2
// and on WebKit, whose <selectedcontent> still clones every option instead of
// the selected one.
const customPicker =
  "HTMLSelectedContentElement" in window &&
  CSS.supports("appearance", "base-select") &&
  selectedContentWorks();
if (customPicker) document.documentElement.dataset.picker = "custom";

function selectedContentWorks() {
  const probe = document.createElement("select");
  probe.hidden = true;
  probe.innerHTML =
    "<button><selectedcontent></selectedcontent></button>" +
    "<option>a</option><option selected>b</option>";
  document.documentElement.append(probe);
  const works = probe.querySelector("selectedcontent")?.textContent === "b";
  probe.remove();
  return works;
}

export function Select({
  children,
  ...props
}: Omit<ComponentPropsWithoutRef<"select">, "multiple" | "size">) {
  return (
    <select
      onKeyDownCapture={(event) => {
        // Let the open picker consume Escape before the surrounding dialog.
        if (event.key === "Escape" && event.target instanceof HTMLOptionElement)
          event.stopPropagation();
      }}
      {...props}
    >
      {customPicker && (
        <button type="button">{createElement("selectedcontent")}</button>
      )}
      {children}
    </select>
  );
}
