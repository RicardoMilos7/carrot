export type BrowserShareRequest =
    | {kind: 'text'; text: string}
    | {kind: 'url'; url: string}
    | {kind: 'file'; file: File};

export type BrowserShareResult = {
    status: 'shared' | 'cancelled' | 'unsupported' | 'not-activated' | 'invalid' | 'refused';
};

export type BrowserShareProvider = Pick<Navigator, 'share'> &
    Partial<Pick<Navigator, 'canShare' | 'userActivation'>>;

export function canShareBrowser(request: BrowserShareRequest, provider?: BrowserShareProvider): boolean;
export function shareBrowser(
    event: MouseEvent, request: BrowserShareRequest, provider?: BrowserShareProvider,
): Promise<BrowserShareResult>;
