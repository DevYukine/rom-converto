import { makeOpStore } from "./_makeOpStore";
import { useUiStore } from "~/stores/ui";

export const useNx2PackStore = makeOpStore("nx2-pack", () => ({
  output: "",
  outputDir: "",
  format: "nup",
  level: 3,
  onConflict: useUiStore().defaultOnConflict,
  skipSpaceCheck: false,
  outputTemplate: "",
}));
