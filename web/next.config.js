const { PHASE_DEVELOPMENT_SERVER } = require("next/constants");

// Development and production generate incompatible webpack runtimes and chunks.
module.exports = (phase) => ({
  distDir: phase === PHASE_DEVELOPMENT_SERVER ? ".next-dev" : ".next",
  // Firebase Hosting serves the static files in `out`.
  output: "export",
  outputFileTracingRoot: __dirname,
});
