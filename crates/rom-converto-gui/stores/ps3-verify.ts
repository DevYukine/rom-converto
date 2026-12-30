import { makeOpStore } from "./_makeOpStore";

export const usePs3VerifyStore = makeOpStore("ps3-verify", () => ({
  input: "",
}));
