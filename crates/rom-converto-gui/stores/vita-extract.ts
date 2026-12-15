import { makeOpStore } from "./_makeOpStore";
import { useUiStore } from "~/stores/ui";

export const useVitaExtractStore = makeOpStore("vita-extract", () => ({
  input: "",
  outputDir: "",
  onConflict: useUiStore().defaultOnConflict,
  skipSpaceCheck: false,
  outputTemplate: "",
  recursive: true,
  maxDepth: null as number | null,
}));
