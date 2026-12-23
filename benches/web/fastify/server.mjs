import Fastify from 'fastify';
import { serve } from '../cluster.mjs';

const app = Fastify();
const body = {
	type: 'object',
	required: ['email', 'items'],
	properties: {
		email: { type: 'string', format: 'email' },
		note: { type: 'string', maxLength: 200 },
		items: {
			type: 'array',
			minItems: 1,
			maxItems: 50,
			items: {
				type: 'object',
				required: ['sku', 'quantity', 'price_cents'],
				properties: {
					sku: { type: 'string', minLength: 1, maxLength: 20 },
					quantity: { type: 'integer', minimum: 1, maximum: 100 },
					price_cents: { type: 'integer', minimum: 1 },
				},
			},
		},
	},
};
const reply = (properties) => ({ response: { 200: { type: 'object', properties } } });
const int = { type: 'integer' };

app.get('/api/plaintext', (req, res) => res.type('text/plain').send('Hello, World!'));
app.get('/api/json', { schema: reply({ message: { type: 'string' } }) }, (req, res) => res.send({ message: 'Hello, World!' }));
app.post(
	'/api/users/:id/orders',
	{
		schema: {
			params: { type: 'object', properties: { id: int } },
			body,
			...reply({ user_id: int, lines: int, total_cents: int }),
		},
	},
	(req, res) => {
		const { items } = req.body;
		res.send({
			user_id: req.params.id,
			lines: items.length,
			total_cents: items.reduce((sum, i) => sum + i.quantity * i.price_cents, 0),
		});
	},
);
serve((port) => app.listen({ port, host: '127.0.0.1' }));
