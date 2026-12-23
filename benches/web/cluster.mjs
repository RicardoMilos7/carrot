// One process per worker, as Node's documentation recommends for several cores.
import cluster from 'node:cluster';

export function serve(start) {
	const workers = Number(process.env.WORKERS);
	if (cluster.isPrimary && workers > 1) {
		for (let i = 0; i < workers; i++) cluster.fork();
	} else {
		start(Number(process.env.PORT));
	}
}
