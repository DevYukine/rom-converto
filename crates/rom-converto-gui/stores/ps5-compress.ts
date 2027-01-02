import { makeOpStore } from "./_makeOpStore";
import { useUiStore } from "~/stores/ui";

export const usePs5CompressStore = makeOpStore("ps5-compress", () => ({
  outputDir: "",
  onConflict: useUiStore().defaultOnConflict,
  skipSpaceCheck: false,
  outputTemplate: "",
  reportFile: "",
  verifyAfter: false,
  deleteSource: false,
  recursive: true,
  maxDepth: null as number | null,
}));
