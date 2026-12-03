import { makeOpStore } from "./_makeOpStore";
import type { NxVerifyResult } from "./nx-verify";

export const useNx2VerifyStore = makeOpStore("nx2-verify", () => ({
  input: "",
  verdict: null as NxVerifyResult | null,
}));
