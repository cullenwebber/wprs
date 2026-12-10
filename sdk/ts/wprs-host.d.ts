declare module "wprs:extension/host@1.0.0" {
  export function hostCall(requestJson: string): string;
}

declare namespace JSX {
  type Element = import("./wprs").SafeHtml;
  interface IntrinsicElements {
    [elemName: string]: Record<string, unknown>;
  }
}
