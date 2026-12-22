import { Elysia, t } from 'elysia';

new Elysia()
	.get('/api/plaintext', 'Hello, World!')
	.get('/api/json', () => ({ message: 'Hello, World!' }))
	.post(
		'/api/users/:id/orders',
		({ params, body }) => ({
			user_id: params.id,
			lines: body.items.length,
			total_cents: body.items.reduce((sum, i) => sum + i.quantity * i.price_cents, 0),
		}),
		{
			params: t.Object({ id: t.Numeric() }),
			body: t.Object({
				email: t.String({ format: 'email' }),
				note: t.Optional(t.String({ maxLength: 200 })),
				items: t.Array(
					t.Object({
						sku: t.String({ minLength: 1, maxLength: 20 }),
						quantity: t.Integer({ minimum: 1, maximum: 100 }),
						price_cents: t.Integer({ minimum: 1 }),
					}),
					{ minItems: 1, maxItems: 50 },
				),
			}),
		},
	)
	.listen({ port: Number(process.env.PORT), hostname: '127.0.0.1' });
