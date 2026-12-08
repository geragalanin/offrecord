import { defineConfig } from "wxt";

/**
 * Public half of the extension signing key. It pins the extension ID to
 * dliknlimicbmmofejghbldneclgkofel, which the native messaging host manifest
 * allows (see crates/offrecord-core/src/native_host.rs).
 */
const PUBLIC_KEY =
  "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAxIYtMJ4a8GLf6ot8A2CDOtvUpextY29+pptIITdndDQ91QJvASsFbGf9jclOGaE4U+PYzRBhCzwgGHL8qruQ3mT/aSjjqjbHKI25RQxoKu0X8TG8xq+KnZNlY9iolB93R2U/thOO3G1Iofko6Sb4IOzZimTb/bOzpI5aCse/OfsM/lST+hyv8Qm7Jpn+3a1ysKJqzUCD/5KYJCL52stKplg8FGrus3b5wUObdHl0nNSsxxaL00GiRgKAR2ycoRKbHeX8Y+2kAAlasvt8uinuE3QQV2se0gcl/Ykwa2Gfa9gCSNFF73mre/8qvFn1XH48H9Y9ZNS81rH4yrHpcbrDaQIDAQAB";

export default defineConfig({
  manifest: {
    name: "Offrecord",
    description: "Record Google Meet and Microsoft Teams calls to your own computer.",
    key: PUBLIC_KEY,
    minimum_chrome_version: "126",
    permissions: ["tabCapture", "offscreen", "activeTab", "nativeMessaging", "storage"],
    action: { default_title: "Offrecord" },
    commands: {
      "toggle-recording": {
        suggested_key: { default: "Alt+Shift+R" },
        description: "Start or stop recording the current tab",
      },
    },
  },
});
