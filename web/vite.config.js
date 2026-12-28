export default {
  // Fonts stay as files, because the content policy blocks inlined ones.
  build: { assetsInlineLimit: 0 },
  server: { proxy: { "/api": "http://127.0.0.1:4180" } },
};
