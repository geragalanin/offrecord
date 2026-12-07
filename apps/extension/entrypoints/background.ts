export default defineBackground(() => {
  console.info("Offrecord background started", { id: browser.runtime.id });
});
