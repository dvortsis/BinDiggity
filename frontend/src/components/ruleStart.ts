import { createContext, useContext } from "react";
import type { MemberExpr } from "../contracts";
import type { RuleStart } from "./ruleModel";

const Build = createContext<((start: RuleStart) => void) | null>(null);
export const RuleStartProvider = Build.Provider;
/** Opens the rule builder with something in it. `null` where there is no Rules page to go to. */
export const useBuildRule = () => useContext(Build);

/** One condition for all of them, or null without any. */
export function together(node: "and" | "or", exprs: readonly (MemberExpr | null | undefined | false)[]): MemberExpr | null {
  const value = exprs.filter(expr => !!expr);
  return value.length > 1 ? { node, value } : value[0] ?? null;
}
