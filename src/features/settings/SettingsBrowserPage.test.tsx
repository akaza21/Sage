import { fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";

const getPreferences = vi.fn();
const setPreferences = vi.fn();
const getDeveloperMode = vi.fn();
const setDeveloperMode = vi.fn();
const siteSettings = vi.fn();
const nativeInvokeMock = await vi.hoisted(async () =>
  (await import("../../test/__tests__/tauri")).createNativeInvokeMock(),
);
const runtime = {
  get desktop() {
    return nativeInvokeMock.isTauriRuntime();
  },
  set desktop(value: boolean) {
    nativeInvokeMock.setRuntime(value);
  },
};

vi.mock("../../ports/nativeInvoke", () => ({
  isTauriRuntime: nativeInvokeMock.isTauriRuntime,
}));
vi.mock("@tauri-apps/api/event", async () => {
  const { createNativeEventMock } = await import("../../test/__tests__/tauri");
  return { listen: createNativeEventMock().listen };
});
vi.mock("../../ports/nativeBrowserPreferencesPort", () => ({
  browserPreferences: () => getPreferences(),
  browserSetPreferences: (value: unknown) => setPreferences(value),
  browserDeveloperMode: () => getDeveloperMode(),
  browserSetDeveloperMode: (enabled: boolean) => setDeveloperMode(enabled),
}));
vi.mock("../../ports/nativeBrowserDownloadFolderPort", async (actual) => ({
  ...(await actual<Record<string, unknown>>()),
  browserDownloadFolder: async () => ({ path: null, available: false }),
  browserChooseDownloadFolder: vi.fn(),
  browserResetDownloadFolder: vi.fn(),
}));
vi.mock("../../ports/nativeBrowserPort", () => ({
  browserClearData: vi.fn(),
  closeBrowser: vi.fn(),
  browserSiteSettingReset: vi.fn(),
}));
vi.mock("../../ports/nativeBrowserSiteSettingsPort", () => ({
  browserSiteSettings: () => siteSettings(),
}));

import { resetBrowserPreferencesForTests } from "../browser/browserPreferencesStore";
import { matchingSettingsEntryIds } from "../../domain/settingsNavigation";
import { SettingsBrowserPage } from "./SettingsBrowserPage";

const all = () => matchingSettingsEntryIds("", "browser");

beforeEach(() => {
  runtime.desktop = true;
  getPreferences.mockResolvedValue({ showFullUrl: false });
  setPreferences.mockImplementation(async (value: unknown) => value);
  getDeveloperMode.mockResolvedValue({ available: false, enabled: false });
  setDeveloperMode.mockImplementation(async (enabled: boolean) => ({
    available: true,
    enabled,
  }));
  siteSettings.mockResolvedValue({
    staleSites: [],
    settings: [
      { origin: "https://a.example", kind: "camera", decision: "allow" },
    ],
  });
  resetBrowserPreferencesForTests();
});

it("lists the General settings that Sage's browser supports", async () => {
  render(<SettingsBrowserPage visible={all()} />);
  expect(screen.getByRole("heading", { name: "Browser" })).toBeVisible();
  const general = screen.getByRole("group", { name: "General" });
  const toggle = await screen.findByRole("switch", { name: "Show full URL" });
  expect(general).toContainElement(toggle);
  expect(toggle).toHaveAccessibleDescription(
    "Include the path, query, and fragment in the address bar. Default: Off",
  );
  const clear = screen.getByRole("button", { name: "Clear browsing data" });
  expect(clear).toBeEnabled();
  expect(clear).toHaveAccessibleDescription(
    "Clear browsing history, cookies, site data, and cache from the built-in browser. Every browser tab closes.",
  );
  expect(general).toHaveTextContent("Browsing data");
});

it("loads the stored choice and saves a change through Rust", async () => {
  getPreferences.mockResolvedValue({ showFullUrl: true });
  render(<SettingsBrowserPage visible={all()} />);
  const toggle = await screen.findByRole("switch", { name: "Show full URL" });
  await vi.waitFor(() => expect(toggle).toBeChecked());
  expect(toggle).toBeEnabled();
  fireEvent.click(toggle);
  expect(toggle).not.toBeChecked();
  expect(setPreferences).toHaveBeenCalledWith({ showFullUrl: false });
});

it("keeps the toggle disabled and says why when loading fails", async () => {
  getPreferences.mockRejectedValue(new Error("unavailable"));
  render(<SettingsBrowserPage visible={all()} />);
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "Browser settings could not be loaded.",
  );
  expect(screen.getByRole("switch", { name: "Show full URL" })).toBeDisabled();
  getPreferences.mockResolvedValue({ showFullUrl: true });
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  await vi.waitFor(() =>
    expect(screen.getByRole("switch", { name: "Show full URL" })).toBeChecked(),
  );
  expect(screen.queryByRole("alert")).toBeNull();
});

it("hides entries the search filtered out", () => {
  render(
    <SettingsBrowserPage
      visible={matchingSettingsEntryIds("cookies", "browser")}
    />,
  );
  expect(screen.queryByRole("switch", { name: "Show full URL" })).toBeNull();
  expect(
    screen.getByRole("button", { name: "Clear browsing data" }),
  ).toBeVisible();
});

it("lists saved site permissions in their own group", async () => {
  render(<SettingsBrowserPage visible={all()} />);
  const group = screen.getByRole("group", { name: "Site permissions" });
  const table = await within(group).findByRole("table");
  expect(table).toHaveAccessibleDescription(
    /apply to every browser tab and stay after Clear browsing data/,
  );
  expect(
    within(table).getByRole("combobox", {
      name: "Camera for https://a.example",
    }),
  ).toHaveValue("allow");
});

it("finds site permissions by the kinds they cover", () => {
  render(
    <SettingsBrowserPage
      visible={matchingSettingsEntryIds("microphone", "browser")}
    />,
  );
  expect(screen.getByRole("group", { name: "Site permissions" })).toBeVisible();
  expect(screen.queryByRole("switch", { name: "Show full URL" })).toBeNull();
});

it("explains that browser settings need the desktop app", () => {
  runtime.desktop = false;
  render(<SettingsBrowserPage visible={all()} />);
  expect(screen.getByRole("status")).toHaveTextContent(
    "Browser settings are available in the Sage desktop app.",
  );
  expect(screen.queryByRole("switch")).toBeNull();
  expect(getPreferences).not.toHaveBeenCalled();
  expect(screen.queryByRole("group", { name: "Site permissions" })).toBeNull();
  expect(siteSettings).not.toHaveBeenCalled();
});

it("offers developer mode off by default, names its risk, and saves through Rust", async () => {
  const allowedMethods = [
    "Runtime.evaluate",
    "Page.reload",
    "Page.getLayoutMetrics",
  ];
  getDeveloperMode.mockResolvedValue({
    available: true,
    enabled: false,
    allowedMethods,
  });
  render(<SettingsBrowserPage visible={all()} />);
  const group = await screen.findByRole("group", { name: "Developer mode" });
  const toggle = screen.getByRole("switch", {
    name: "Enable CDP access",
  });
  expect(group).toContainElement(toggle);
  expect(group).toHaveTextContent("Elevated risk");
  expect(group).toHaveTextContent(
    "Runtime.evaluate is limited to explicitly approved agents; results over 256 KiB are rejected.",
  );
  expect(group).toHaveTextContent(
    "CDP can allocate inline strings before Sage can check their size.",
  );
  expect(toggle).not.toBeChecked();
  expect(toggle).toHaveAccessibleDescription(
    /Runtime.evaluate, Page.reload, Page.getLayoutMetrics.*Scripts can access data available to the page.*Default: Off$/,
  );
  expect(group).not.toHaveTextContent("Full CDP access");
  fireEvent.click(toggle);
  expect(setDeveloperMode).toHaveBeenCalledWith(true);
  await vi.waitFor(() => expect(toggle).toBeChecked());
  fireEvent.click(toggle);
  expect(setDeveloperMode).toHaveBeenLastCalledWith(false);
  await vi.waitFor(() => expect(toggle).not.toBeChecked());
});

it("hides developer mode where the browser has no CDP", async () => {
  render(<SettingsBrowserPage visible={all()} />);
  await screen.findByRole("switch", { name: "Show full URL" });
  await vi.waitFor(() => expect(getDeveloperMode).toHaveBeenCalled());
  expect(screen.queryByRole("group", { name: "Developer mode" })).toBeNull();
});

it("says so when developer mode cannot be changed, and keeps Rust's value", async () => {
  getDeveloperMode.mockResolvedValue({ available: true, enabled: false });
  setDeveloperMode.mockRejectedValue(new Error("unavailable"));
  render(<SettingsBrowserPage visible={all()} />);
  const toggle = await screen.findByRole("switch", {
    name: "Enable CDP access",
  });
  fireEvent.click(toggle);
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "Couldn't change developer mode. Try again.",
  );
  expect(toggle).not.toBeChecked();
});

it("lists the download location under its own Downloads group", async () => {
  render(<SettingsBrowserPage visible={all()} />);
  const downloads = screen.getByRole("group", { name: "Downloads" });
  expect(downloads).toHaveTextContent("Download location");
  expect(
    await screen.findByRole("button", { name: "Change…" }),
  ).toBeInTheDocument();
});

it("hides the Downloads group outside the desktop app", () => {
  runtime.desktop = false;
  render(<SettingsBrowserPage visible={all()} />);
  expect(screen.queryByRole("group", { name: "Downloads" })).toBeNull();
});
