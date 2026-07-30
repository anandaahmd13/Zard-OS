// @vitest-environment jsdom

import "@testing-library/jest-dom/vitest";
import { render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { client } from "./lib/client";
import { useWorkspace } from "./store/workspace";

vi.mock("./lib/client", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./lib/client")>();
  return {
    ...actual,
    client: {
      ...actual.client,
      getAppState: vi.fn(),
      onTerminalOutput: vi.fn().mockResolvedValue(() => undefined),
      onTerminalExit: vi.fn().mockResolvedValue(() => undefined),
    },
  };
});

describe("App startup", () => {
  beforeEach(() => {
    vi.mocked(client.getAppState).mockResolvedValue({
      projects: [],
      terminalProfiles: [],
    });
    useWorkspace.setState({
      appState: null,
      loading: true,
      startupError: null,
      activeProjectId: undefined,
      activeSessionId: undefined,
      terminalTabs: [],
      activeTerminalId: undefined,
      toasts: [],
    });
  });

  it("renders an empty workspace without an external-store update loop", async () => {
    render(<App />);

    await waitFor(() => expect(client.getAppState).toHaveBeenCalledOnce());
    expect(await screen.findByText("Bring your work into Zard OS")).toBeInTheDocument();
    expect(screen.getByLabelText("Add project")).toBeInTheDocument();
  });
});
