<?php
declare(strict_types=1);

require_once __DIR__ . '/../php/wprs.php';
$fixture = json_decode(file_get_contents(__DIR__ . '/post_meta_batch_cases.json'), true, flags: JSON_THROW_ON_ERROR);
foreach ($fixture['cases'] as $case) {
    $calls = [];
    WprsHost::$transport = static function (array $payload) use (&$calls, $case): array {
        $calls[] = $payload;
        return ['ok' => true, 'data' => $case['host_data']];
    };
    $data = WprsHost::getPostMetaBatch($case['post_ids'], $case['keys']);
    if ($data !== $case['host_data'] || $calls !== [[
        'op' => 'get_post_meta_batch', 'post_ids' => $case['post_ids'], 'keys' => $case['keys'],
    ]]) {
        throw new RuntimeException($case['name']);
    }
}
