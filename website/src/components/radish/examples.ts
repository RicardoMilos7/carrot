import { readFileSync } from 'node:fs';
import { basename } from 'node:path';

export interface RadishExampleGuide {
	label: string;
	/** Path relative to /radish/, for example "docs/forms/". */
	href: string;
}

interface RadishExampleDefinition {
	id: string;
	sourceFile?: string;
	category: string;
	title: string;
	description: string;
	points: string[];
	captureFile?: string;
	image?: string;
	/** Optional dark-palette capture for the same app. */
	imageNight?: string;
	imageAlt?: string;
	guide?: RadishExampleGuide;
}

export interface RadishExample extends RadishExampleDefinition {
    file: string;
    sourceFile: string;
    browser: true;
    source: string;
}

const definitions: RadishExampleDefinition[] = [
	{
		id: 'peaks',
		sourceFile: 'website/browser-examples/peaks.ct',
		category: 'Drawing',
		title: 'Pixel Peaks',
		description: 'Switch the light over a mountain lake. One typed message changes the entire palette.',
		points: ['One model holds the time of day', 'The canvas draws the same scene with three palettes'],
		image: 'peaks.png',
		imageAlt: 'A pink sunset reflected in a mountain lake, with Dawn, Dusk and Night buttons.',
		guide: { label: 'Draw a custom view', href: 'docs/rendering/' },
	},
	{
		id: 'loom',
		sourceFile: 'website/browser-examples/loom.ct',
		category: 'Drawing',
		title: 'Print workshop',
		description: 'Shuffle the tiles, change the inks or reset the print. Each motif uses the same clipped drawing area.',
		points: ['The seed determines the pattern', 'Ink changes preserve the tile layout'],
		image: 'loom.png',
		imageAlt: 'A geometric print of circles, stripes and arcs with controls for changing the tiles and inks.',
		guide: { label: 'Draw a custom view', href: 'docs/rendering/' },
	},
	{
		id: 'counter',
		category: 'Getting started',
		title: 'Counter',
		description:
			'One owned model, a typed message enum and a pure view. Run the browser version and try each button, then open the code that handles its messages.',
		points: [
			'Messages describe intent instead of mutating the tree',
			'Stable keys preserve widget identity across frames',
			'The browser adapter handles presentation, not the counter state',
		],
		captureFile: 'website/native-examples/radish-capture.ct',
		image: 'counter-day.png',
		imageNight: 'counter-night.png',
		imageAlt:
			'The Carrot counter app in its light palette, showing count 6, minus and plus buttons, and a half-filled progress indicator.',
		guide: { label: 'Read the getting-started guide', href: 'docs/' },
	},
	{
		id: 'asset-studio',
		category: 'Rendering',
		title: 'Asset studio',
		description:
			'One named catalog loads a PNG illustration and a theme-tinted SVG icon. The browser supplies the bytes before the first frame; Radish decodes and displays them.',
		points: [
			'Assets are declared once and available before first paint',
			'The same SVG mask follows the light and dark foreground colors',
			'Artwork comes from the same site, with no external service',
		],
		captureFile: 'packages/radish/examples/asset_gallery.ct',
		image: 'asset-studio-day.png',
		imageNight: 'asset-studio-night.png',
		imageAlt:
			'Radish Asset studio shows a pink sunset PNG next to a pulse-shaped SVG icon that uses the current theme foreground.',
		guide: { label: 'Load named images and icons', href: 'docs/desktop/#load-named-images-and-vector-icons' },
	},
	{
		id: 'sprite-editor',
		category: 'Creative tools',
		title: 'Sprite editor',
		description:
			'Paint a single-layer 32×32 sprite on a crisp zoomable canvas, step back one stroke at a time, and work directly in the browser without a service.',
		points: [
			'Brush, eraser and selectable palette on a pixel-aligned canvas',
			'A stroke is one undo operation, even when it crosses many pixels',
			'Pointer input is routed through the browser host',
		],
		captureFile: 'packages/radish/examples/sprite-editor/src/main.ct',
		image: 'sprite-editor.png',
		imageAlt:
			'Offline sprite editor with a zoomed pixel canvas, color swatches, brush and eraser tools, and PNG file controls.',
		guide: { label: 'Draw with Radish', href: 'docs/rendering/' },
	},
	{
		id: 'form-validation',
		category: 'Forms & inputs',
		title: 'Typed form validation',
		description:
			'Keep an editable draft and explain invalid input on submit. The error stays attached to the field and is mirrored by a keyed live region.',
		points: [
			'Validation never steals focus or rewrites the draft',
			'Accessible name, hint and error travel with the field',
			'Type in the live draft and submit to see the validation state',
		],
		captureFile: 'website/native-examples/radish-capture.ct',
		image: 'form.png',
		imageAlt:
			'A Radish profile form with the display name Alex, a Ready to save message, and a Save profile button.',
		guide: { label: 'Build typed forms', href: 'docs/forms/' },
	},
	{
		id: 'layout-and-styling',
		category: 'Layout & styling',
		title: 'Layout and reusable styles',
		description:
			'Compose rows and columns, then override only the states a control needs. Hover, pressed and focus colors are part of the same local Style.',
		points: [
			'Flex-like column and row builders with spacing',
			'Local Style overrides inherit everything else from the theme',
			'Radio controls and buttons share one explicit focus ring',
		],
		captureFile: 'packages/radish/examples/filters.ct',
		image: 'filters.png',
		imageAlt:
			'A harvest planner showing five crops, with Ready to pick selected in a filter panel below the Filter crops button.',
		guide: { label: 'Style and inspect an app', href: 'docs/styling/' },
	},
	{
		id: 'screen-stack',
		category: 'Navigation',
		title: 'Navigate between screens',
		description:
			'Put routes in a ScreenStack and build only the active screen. Pushing Preview keeps the draft in the model and returning restores focus.',
		points: [
			'push, replace, back and reset share one typed history',
			'Stale messages from earlier visits are rejected by accept',
			'The app owns its history instead of replacing browser history',
		],
		captureFile: 'packages/radish/examples/navigation.ct',
		image: 'navigation.png',
		imageAlt:
			'Field Library shows the French Breakfast seed packet after returning from a preview, with the planting note preserved and Preview note focused.',
		guide: { label: 'Guide: navigate between screens', href: 'docs/#navigate-between-screens' },
	},
	{
		id: 'persisted-tasks',
		category: 'State & tasks',
		title: 'Persisted task list',
		description:
			'A serializable task model rendered with checkboxes. Toggling a row updates the model, and the browser stores the list on this origin when storage is available.',
		points: [
			'Serialize and Deserialize keep model data portable',
			'Each checkbox uses its item ID as a stable key',
			'Reset this demo to clear its own data, not other site storage',
		],
		captureFile: 'website/native-examples/radish-capture.ct',
		image: 'tasks.png',
		imageAlt:
			'A Radish task list with one completed task, two unchecked tasks, and an Add task button.',
		guide: { label: 'Guide: drive and test a model', href: 'docs/testing/' },
	},
	{
		id: 'undo-notices',
		category: 'Effects & notices',
		title: 'Undo without a dialog',
		description:
			'Removing a task pushes an in-window Notice with an owned undo snapshot. Activating Undo restores the task at its original index.',
		points: [
			'NoticeQueue keeps transient actions inside the window',
			'The undo payload lives in the model, not in a closure',
			'Short windows keep every notice reachable by keyboard',
		],
		captureFile: 'packages/radish/examples/undo_notice.ct',
		image: 'undo-notice.png',
		imageAlt:
			'A market shortlist with two remaining tasks and a Task removed notice offering Undo and Dismiss.',
		guide: { label: 'Guide: style and inspect an application', href: 'docs/styling/' },
	},
	{
		id: 'delivery-calendar',
		category: 'Forms & inputs',
		title: 'Typed calendar input',
		description:
			'A DatePicker keeps its own popup, keyboard grid and draft text. The app only sees committed civil dates and can still capture the view headlessly.',
		points: [
			'DatePicker composes into any Element tree',
			'Popup layers are declared by the app as stack children',
			'Try the date grid with the keyboard',
		],
		captureFile: 'packages/radish/examples/delivery_date.ct',
		image: 'delivery-date.png',
		imageAlt:
			'Radish date dialog for December 2026. Early dates are disabled, and the focused delivery date is outlined.',
		guide: { label: 'Guide: typed controls and forms', href: 'docs/forms/' },
	},
	{
		id: 'chart-canvas',
		category: 'Rendering',
		title: 'Chart canvas',
		description:
			'Draw bars into a DisplayList and paint it with the software renderer. Change the season to repaint the chart live.',
		points: [
			'DisplayList primitives are clipped and scaled by the renderer',
			'Canvas 2D works when browser WebGPU is unavailable',
			'Damage tracking skips work when the scene has not changed',
		],
		captureFile: 'website/native-examples/radish-capture.ct',
		image: 'chart.png',
		imageAlt:
			'Four light red bars at different heights, rendered on a dark radish-colored canvas.',
		guide: { label: 'Guide: rendering and custom widgets', href: 'docs/rendering/' },
	},
    {
        id: 'clipboard-notes',
        category: 'Browser only',
        title: 'Copy a note',
        description: 'Ask the browser to copy a Radish draft only when you activate Copy. The app reports success or refusal alongside the text.',
        points: [
            'The JavaScript package exposes a named clipboard capability',
            'No clipboard access on page load',
            'A denied request stays visible in the app',
        ],
        guide: { label: 'Use browser capabilities', href: 'docs/browser/' },
    },
    {
        id: 'local-draft',
        category: 'Browser only',
        title: 'Keep a local draft',
        description: 'Save a draft to browser storage and restore it without a server. The demo owns a single bounded storage key.',
        points: [
            'Save and restore stay in the app’s typed update path',
            'State is local to this browser and origin',
            'Storage failure does not erase the editor’s current draft',
        ],
        guide: { label: 'Use browser capabilities', href: 'docs/browser/' },
    },
];

// The static generator, browser asset builder and example checker share this exact source.
const root = new URL('../../../../', import.meta.url);
export const examples: RadishExample[] = definitions.map((example) => {
    const sourceFile = example.sourceFile ?? `packages/radish/browser-examples/${example.id}.ct`;
    return {
        ...example,
        sourceFile,
        browser: true,
        file: basename(sourceFile),
        source: readFileSync(new URL(sourceFile, root), 'utf8').replace(/\r\n/g, '\n'),
    };
});
