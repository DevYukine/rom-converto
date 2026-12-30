import { makeOpStore } from "./_makeOpStore";
import { useUiStore } from "~/stores/ui";

export const usePs4ToZarStore = makeOpStore("ps4-to-zar", () => ({
  input: "",
  output: "",
  onConflict: useUiStore().defaultOnConflict,
  keys: "",
  skipSpaceCheck: false,
  outputTemplate: "",
  reportFile: "",
  verifyAfter: false,
  recursive: true,
  maxDepth: null as number | null,
}));
