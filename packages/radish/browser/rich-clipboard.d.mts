export interface ClipboardRepresentations {
  readonly plain: string;
  readonly html: string | null;
}

export interface RichClipboardHost {
  read(event: Event): Promise<ClipboardRepresentations>;
  write(event: Event, data: { plain: string; html?: string | null }): Promise<void>;
}

export function createRichClipboard(options?: {
  navigator?: Pick<Navigator, "clipboard" | "userActivation">;
  ClipboardItem?: typeof ClipboardItem;
}): RichClipboardHost;
