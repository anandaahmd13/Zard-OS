import { describe, expect, it } from "vitest";
import { defaultProfiles, errorMessage, isTauriRuntime } from "./client";

describe("Tauri client boundary", () => {
  it("reports a non-Tauri runtime without crashing", () => {
    expect(isTauriRuntime()).toBe(false);
  });

  it("extracts stable backend error messages", () => {
    expect(errorMessage({ code: "CONFLICT", message: "port is unavailable" })).toBe(
      "port is unavailable",
    );
    expect(errorMessage("plain failure")).toBe("plain failure");
  });

  it("keeps command restoration opt-in", () => {
    const restorable = defaultProfiles.filter((profile) => profile.restoreOnLaunch);
    expect(restorable.map((profile) => profile.kind)).toEqual(["dev"]);
    expect(defaultProfiles.find((profile) => profile.kind === "shell")?.restoreOnLaunch).toBe(false);
  });
});
