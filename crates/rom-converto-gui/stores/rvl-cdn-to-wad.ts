import { makeOpStore } from "./_makeOpStore";
import { useUiStore } from "~/stores/ui";

export const useRvlCdnToWadStore = makeOpStore("rvl-cdn-to-wad", () => ({
  output: "",
  outputDir: "",
  cleanup: false,
  recursive: false,
  onConflict: useUiStore().defaultOnConflict,
  skipSpaceCheck: false,
  outputTemplate: "",
}));
