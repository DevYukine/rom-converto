import { makeOpStore } from "./_makeOpStore";
import { useUiStore } from "~/stores/ui";

export const useWupCdnToWuaStore = makeOpStore("wup-cdn-to-wua", () => ({
  cdnDir: "",
  output: "",
  outputDir: "",
  cleanup: false,
  recursive: false,
  onConflict: useUiStore().defaultOnConflict,
  skipSpaceCheck: false,
  outputTemplate: "",
}));
