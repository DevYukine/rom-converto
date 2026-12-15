import { makeOpStore } from "./_makeOpStore";
import { useUiStore } from "~/stores/ui";

export const useNxPackStore = makeOpStore("nx-pack", () => ({
  output: "",
  outputDir: "",
  keys: "",
  format: "nup",
  level: 3,
  onConflict: useUiStore().defaultOnConflict,
  skipSpaceCheck: false,
  outputTemplate: "",
}));
