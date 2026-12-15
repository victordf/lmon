<?php
// lmon bridge: enviado pelo stdin (`php -- <comando> [args]`), roda na raiz do projeto.
// Inicializa o Laravel e imprime uma única linha `__LMON__{json}`.

error_reporting(E_ALL & ~E_DEPRECATED & ~E_USER_DEPRECATED);
ini_set('display_errors', 'stderr');

function lmon_out(array $data): void
{
    while (ob_get_level() > 0) {
        ob_end_clean();
    }
    $flags = JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_INVALID_UTF8_SUBSTITUTE
        | JSON_PARTIAL_OUTPUT_ON_ERROR;
    fwrite(STDOUT, '__LMON__' . json_encode($data, $flags) . "\n");
}

function lmon_job(string $payload, array $extra): array
{
    $p = json_decode($payload, true);
    if (!is_array($p)) {
        $p = ['raw' => $payload];
    }
    return $extra + [
        'name' => $p['displayName'] ?? ($p['job'] ?? '?'),
        'uuid' => $p['uuid'] ?? null,
        'attempts' => isset($p['attempts']) ? (int) $p['attempts'] : null,
        'max_tries' => isset($p['maxTries']) ? (int) $p['maxTries'] : null,
        'timeout' => isset($p['timeout']) ? (int) $p['timeout'] : null,
        'payload' => $p,
    ];
}

function lmon_probe(): array
{
    $conn = config('queue.default');
    $work = \Illuminate\Support\Facades\Artisan::all()['queue:work'] ?? null;
    return [
        'laravel' => app()->version(),
        'php' => PHP_VERSION,
        'connection' => $conn,
        'driver' => config("queue.connections.$conn.driver"),
        'queue' => config("queue.connections.$conn.queue", 'default'),
        'work_json' => $work ? $work->getDefinition()->hasOption('json') : false,
        'horizon' => class_exists(\Laravel\Horizon\Horizon::class),
    ];
}

function lmon_redis_queues($redis, string $default, array $extra): array
{
    $queues = array_merge([$default], $extra);
    try {
        $prefix = (string) config('database.redis.options.prefix', '');
        foreach ((array) $redis->keys('queues:*') as $key) {
            if ($prefix !== '' && str_starts_with($key, $prefix)) {
                $key = substr($key, strlen($prefix));
            }
            $name = substr($key, strlen('queues:'));
            if ($name !== '' && !preg_match('/:(reserved|delayed|notify)$/', $name)) {
                $queues[] = $name;
            }
        }
    } catch (\Throwable $e) {
        // KEYS bloqueado ou indisponível: fica só com as filas conhecidas.
    }
    return array_values(array_unique(array_filter($queues)));
}

function lmon_zset($redis, string $key, int $limit): array
{
    $items = $redis->zrangebyscore($key, '-inf', '+inf', [
        'withscores' => true,
        'limit' => [0, $limit],
    ]);
    return is_array($items) ? $items : [];
}

function lmon_snapshot(int $limit, array $extraQueues): array
{
    $conn = config('queue.default');
    $cfg = config("queue.connections.$conn") ?? [];
    $driver = $cfg['driver'] ?? null;
    $out = [
        'connection' => $conn,
        'driver' => $driver,
        'now' => time(),
        'jobs' => [],
        'sizes' => [],
        'failed' => [],
        'failed_total' => 0,
    ];

    if ($driver === 'database') {
        $db = \Illuminate\Support\Facades\DB::connection($cfg['connection'] ?? null);
        $table = $cfg['table'] ?? 'jobs';
        foreach ($db->table($table)->orderBy('id')->limit($limit)->get() as $r) {
            $state = $r->reserved_at ? 'running' : ($r->available_at > time() ? 'delayed' : 'pending');
            $out['jobs'][] = lmon_job($r->payload, [
                'id' => (string) $r->id,
                'queue' => $r->queue,
                'attempts' => (int) $r->attempts,
                'state' => $state,
                'since' => (int) ($r->reserved_at ?: $r->created_at),
                'available_at' => (int) $r->available_at,
            ]);
        }
        foreach ($db->table($table)->selectRaw('queue, count(*) as total')->groupBy('queue')->get() as $r) {
            $out['sizes'][$r->queue] = (int) $r->total;
        }
    } elseif ($driver === 'redis') {
        $redis = app('redis')->connection($cfg['connection'] ?? null);
        foreach (lmon_redis_queues($redis, $cfg['queue'] ?? 'default', $extraQueues) as $q) {
            $key = "queues:$q";
            foreach ((array) $redis->lrange($key, 0, $limit - 1) as $p) {
                $out['jobs'][] = lmon_job($p, ['queue' => $q, 'state' => 'pending']);
            }
            // Score do :reserved = quando a reserva expira; do :delayed = quando fica disponível.
            foreach (lmon_zset($redis, "$key:reserved", $limit) as $p => $score) {
                $out['jobs'][] = lmon_job($p, ['queue' => $q, 'state' => 'running', 'available_at' => (int) $score]);
            }
            foreach (lmon_zset($redis, "$key:delayed", $limit) as $p => $score) {
                $out['jobs'][] = lmon_job($p, ['queue' => $q, 'state' => 'delayed', 'available_at' => (int) $score]);
            }
            $out['sizes'][$q] = (int) $redis->llen($key) + (int) $redis->zcard("$key:reserved")
                + (int) $redis->zcard("$key:delayed");
        }
    } else {
        try {
            $out['sizes'][$cfg['queue'] ?? 'default'] = \Illuminate\Support\Facades\Queue::connection($conn)->size();
        } catch (\Throwable $e) {
        }
    }

    try {
        $failer = app('queue.failer');
        $all = method_exists($failer, 'all') ? $failer->all() : [];
        $out['failed_total'] = count($all);
        foreach (array_slice($all, 0, $limit) as $f) {
            $f = (array) $f;
            $out['failed'][] = lmon_job((string) ($f['payload'] ?? ''), [
                'id' => (string) ($f['uuid'] ?? $f['id'] ?? ''),
                'connection' => $f['connection'] ?? null,
                'queue' => $f['queue'] ?? null,
                'failed_at' => (string) ($f['failed_at'] ?? ''),
                'exception' => (string) ($f['exception'] ?? ''),
            ]);
        }
    } catch (\Throwable $e) {
        $out['failed_error'] = $e->getMessage();
    }
    return $out;
}

function lmon_artisan(string $command, array $params): array
{
    $code = \Illuminate\Support\Facades\Artisan::call($command, $params);
    $text = trim(\Illuminate\Support\Facades\Artisan::output());
    if ($code !== 0) {
        throw new \RuntimeException($text !== '' ? $text : "$command terminou com código $code");
    }
    return ['message' => $text];
}

ob_start();
try {
    $root = getcwd();
    require $root . '/vendor/autoload.php';
    $app = require $root . '/bootstrap/app.php';
    $app->make(\Illuminate\Contracts\Console\Kernel::class)->bootstrap();

    $cmd = $argv[1] ?? 'probe';
    $arg = $argv[2] ?? '';
    $data = match ($cmd) {
        'probe' => lmon_probe(),
        'snapshot' => lmon_snapshot((int) ($arg ?: 200), array_slice($argv, 3)),
        'retry' => lmon_artisan('queue:retry', ['id' => [$arg]]),
        'forget' => lmon_artisan('queue:forget', ['id' => $arg]),
        default => throw new \InvalidArgumentException("comando desconhecido: $cmd"),
    };
    lmon_out(['ok' => true, 'data' => $data]);
} catch (\Throwable $e) {
    lmon_out(['ok' => false, 'error' => get_class($e) . ': ' . $e->getMessage()]);
    exit(1);
}
