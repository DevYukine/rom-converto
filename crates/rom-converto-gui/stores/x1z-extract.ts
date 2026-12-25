import { makeOpStore } from "./_makeOpStore";
import { useUiStore } from "~/stores/ui";

export const useX1zExtractStore = makeOpStore("x1z-extract", () => ({
  input: "",
  outputDir: "",
  onConflict: useUiStore().defaultOnConflict,
  skipSpaceCheck: false,
  outputTemplate: "",
  recursive: true,
  maxDepth: null as number | null,
}));
