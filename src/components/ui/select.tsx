import { createElement, type ComponentPropsWithoutRef } from "react";

// Native selects keep their form, focus and keyboard behavior on older WebView2.
const customPicker =
  "HTMLSelectedContentElement" in window &&
  CSS.supports("appearance", "base-select");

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
