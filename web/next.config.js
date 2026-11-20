const { PHASE_DEVELOPMENT_SERVER } = require("next/constants");

// Development and production generate incompatible webpack runtimes and chunks.
module.exports = (phase) => ({
  distDir: phase === PHASE_DEVELOPMENT_SERVER ? ".next-dev" : ".next",
});
