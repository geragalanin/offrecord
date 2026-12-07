export default defineContentScript({
  matches: ["https://meet.google.com/*"],
  main() {
    console.info("Offrecord content script loaded");
  },
});
