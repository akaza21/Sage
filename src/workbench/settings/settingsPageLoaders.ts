export const loadSettingsPasswordsPage = () =>
  import("./SettingsPasswordsPage").then(({ SettingsPasswordsPage }) => ({
    default: SettingsPasswordsPage,
  }));
