import express from 'express';
import { z } from 'zod';
import { serve } from '../cluster.mjs';

const Order = z.object({
	email: z.email(),
	note: z.string().max(200).optional(),
	items: z
		.array(z.object({ sku: z.string().min(1).max(20), quantity: z.int().min(1).max(100), price_cents: z.int().min(1) }))
		.min(1)
		.max(50),
});

const app = express();
app.use(express.json());
app.get('/api/plaintext', (req, res) => res.type('text/plain').send('Hello, World!'));
app.get('/api/json', (req, res) => res.json({ message: 'Hello, World!' }));
app.post('/api/users/:id/orders', (req, res) => {
	const order = Order.safeParse(req.body);
	if (!order.success) return res.status(422).json(order.error.issues);
	const { items } = order.data;
	res.json({
		user_id: Number(req.params.id),
		lines: items.length,
		total_cents: items.reduce((sum, i) => sum + i.quantity * i.price_cents, 0),
	});
});
serve((port) => app.listen(port, '127.0.0.1'));
