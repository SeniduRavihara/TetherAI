/** Runs before the app loads, because Chrome may offer the installation very early. */
export const catchInstall = `addEventListener("beforeinstallprompt",function(e){e.preventDefault();window.tetherInstall=e;dispatchEvent(new Event("tether-install"))});addEventListener("appinstalled",function(){window.tetherInstall=undefined;dispatchEvent(new Event("tether-install"))})`;
