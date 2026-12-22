// The Turnip documentation, in reading order: the sidebar, the previous/next links, and the checks use this list.
export const turnipDocs = [
	{ label: 'Start', pages: [['', 'Install and first app'], ['project', 'Project and CLI'], ['testing', 'Testing'], ['examples', 'Example applications']] },
	{
		label: 'Requests',
		pages: [
			['routing', 'Routing'],
			['extractors', 'Extractors'],
			['validation', 'Validation'],
			['responses', 'Responses and errors'],
			['state', 'State and injection'],
			['layers', 'Middleware and layers'],
		],
	},
	{
		label: 'Web features',
		pages: [
			['sessions', 'Cookies, sessions, CSRF'],
			['auth', 'Authentication'],
			['views', 'Views and static files'],
			['forms', 'Forms and uploads'],
			['realtime', 'WebSocket, SSE, Hub'],
			['openapi', 'OpenAPI and docs page'],
		],
	},
	{ label: 'Data and work', pages: [['data', 'Database and paging'], ['background', 'Jobs, events, cache, mail']] },
	{
		label: 'Run it',
		pages: [
			['operations', 'Operations'],
			['performance', 'Performance'],
			['security', 'Security posture'],
			['deployment', 'Deployment'],
			['configuration', 'Configuration keys'],
			['limitations', 'Known limitations'],
		],
	},
];
