import { makeOpStore } from "./_makeOpStore";
import { useUiStore } from "~/stores/ui";

export const useX1zCompressStore = makeOpStore("x1z-compress", () => ({
  outputDir: "",
  level: 19,
  onConflict: useUiStore().defaultOnConflict,
  skipSpaceCheck: false,
  outputTemplate: "",
  verifyAfter: false,
  deleteSource: false,
}));
