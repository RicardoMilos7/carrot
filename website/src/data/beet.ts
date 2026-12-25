// The Beet documentation, in reading order: the sidebar, the previous/next links, and the checks use this list.
export const beetDocs = [
	{
		label: 'Start',
		pages: [
			['', 'Install and first app'],
			['application', 'Application loop and tasks'],
			['testing', 'Headless testing'],
			['migration', 'Coming from Ratatui'],
		],
	},
	{
		label: 'Screen and layout',
		pages: [
			['buffers', 'Buffers and ANSI diffs'],
			['layout', 'Layout and caching'],
			['styling', 'Styles and themes'],
		],
	},
	{
		label: 'Widgets and controls',
		pages: [
			['widgets', 'Core widgets'],
			['input', 'Focus, shortcuts, and mouse'],
			['editing', 'Text editing and forms'],
			['overlays', 'Menus, dialogs, and palette'],
			['data', 'Virtual lists, trees, and files'],
		],
	},
	{
		label: 'Rich content and motion',
		pages: [
			['documents', 'Markdown and code'],
			['images', 'Images and graphics protocols'],
			['motion', 'Animations and spinners'],
			['charts', 'Charts, canvas, and maps'],
		],
	},
	{
		label: 'Terminal and speed',
		pages: [
			['terminal', 'Sessions, events, and operations'],
			['performance', 'Performance and benchmarks'],
		],
	},
];
