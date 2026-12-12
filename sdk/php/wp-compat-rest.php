<?php
if (!class_exists('WP_Error')) {
    class WP_Error
    {
        /** @var array<string|int, list<string>> */
        public $errors = [];
        /** @var array<string|int, mixed> */
        public $error_data = [];

        public function __construct($code = '', $message = '', $data = '')
        {
            if ($code === '' || $code === null) {
                return;
            }
            $this->add($code, $message, $data);
        }

        public function add($code, $message, $data = ''): void
        {
            $this->errors[$code][] = $message;
            if ($data !== '' && $data !== null) {
                $this->error_data[$code] = $data;
            }
        }

        public function get_error_codes(): array
        {
            return array_keys($this->errors);
        }

        public function get_error_code()
        {
            $codes = $this->get_error_codes();
            return $codes[0] ?? '';
        }

        public function get_error_messages($code = ''): array
        {
            if ($code === '') {
                $all = [];
                foreach ($this->errors as $msgs) {
                    $all = array_merge($all, $msgs);
                }
                return $all;
            }
            return $this->errors[$code] ?? [];
        }

        public function get_error_message($code = '')
        {
            if ($code === '') {
                $code = $this->get_error_code();
            }
            return $this->errors[$code][0] ?? '';
        }

        public function get_error_data($code = '')
        {
            if ($code === '') {
                $code = $this->get_error_code();
            }
            return $this->error_data[$code] ?? '';
        }

        public function has_errors(): bool
        {
            return $this->errors !== [];
        }
    }
}

if (!class_exists('WP_REST_Request')) {
    /** Subset of `WP_REST_Request` built from the host REST dispatch payload. */
    class WP_REST_Request implements ArrayAccess
    {
        /** @var array<string, array<string, mixed>> */
        protected $params = ['URL' => [], 'GET' => [], 'POST' => [], 'JSON' => [], 'defaults' => []];
        /** @var array<string, string> */
        protected $headers = [];
        protected $method = 'GET';
        protected $route = '';
        protected $body = '';

        public function __construct($method = 'GET', $route = '')
        {
            $this->method = strtoupper((string)$method);
            $this->route = (string)$route;
        }

        /**
         * @param array<string, mixed> $payload
         * @param array<string, string> $urlParams
         * @param array<string, mixed> $argSpecs
         */
        public static function fromPayload(array $payload, array $urlParams, array $argSpecs): self
        {
            $r = new self((string)($payload['method'] ?? 'GET'), '/' . trim((string)($payload['route'] ?? ''), '/'));
            $r->params['URL'] = $urlParams;
            $r->params['GET'] = is_array($payload['query'] ?? null) ? $payload['query'] : [];
            $r->params['POST'] = is_array($payload['form'] ?? null) ? $payload['form'] : [];
            $json = $payload['json'] ?? null;
            $r->params['JSON'] = is_array($json) && ($payload['form'] ?? null) === null ? $json : [];
            $r->body = (string)($payload['body'] ?? '');
            foreach ((array)($payload['headers'] ?? []) as $k => $v) {
                $r->headers[strtolower(str_replace('-', '_', (string)$k))] = (string)$v;
            }
            if (!empty($payload['content_type'])) {
                $r->headers['content_type'] = (string)$payload['content_type'];
            }
            foreach ($argSpecs as $key => $spec) {
                if (is_array($spec) && array_key_exists('default', $spec)) {
                    $r->params['defaults'][$key] = $spec['default'];
                }
            }
            return $r;
        }

        /** WP_REST_Request::get_parameter_order(). */
        protected function order(): array
        {
            $order = [];
            if ($this->params['JSON'] !== []) {
                $order[] = 'JSON';
            }
            if (!in_array($this->method, ['GET', 'HEAD'], true)) {
                $order[] = 'POST';
            }
            $order[] = 'GET';
            $order[] = 'URL';
            $order[] = 'defaults';
            return $order;
        }

        public function get_method()
        {
            return $this->method;
        }

        public function get_route()
        {
            return $this->route;
        }

        public function get_param($key)
        {
            foreach ($this->order() as $type) {
                if (array_key_exists($key, $this->params[$type])) {
                    return $this->params[$type][$key];
                }
            }
            return null;
        }

        public function has_param($key): bool
        {
            foreach ($this->order() as $type) {
                if (array_key_exists($key, $this->params[$type])) {
                    return true;
                }
            }
            return false;
        }

        public function set_param($key, $value): void
        {
            $order = $this->order();
            $this->params[$order[0]][$key] = $value;
        }

        public function get_params(): array
        {
            $params = [];
            foreach (array_reverse($this->order()) as $type) {
                foreach ($this->params[$type] as $k => $v) {
                    $params[$k] = $v;
                }
            }
            return $params;
        }

        public function get_url_params()
        {
            return $this->params['URL'];
        }

        public function get_query_params()
        {
            return $this->params['GET'];
        }

        public function get_body_params()
        {
            return $this->params['POST'];
        }

        public function get_json_params()
        {
            return $this->params['JSON'] !== [] ? $this->params['JSON'] : null;
        }

        public function get_default_params()
        {
            return $this->params['defaults'];
        }

        public function get_body()
        {
            return $this->body;
        }

        public function get_header($key)
        {
            return $this->headers[strtolower(str_replace('-', '_', (string)$key))] ?? null;
        }

        public function get_headers()
        {
            $out = [];
            foreach ($this->headers as $k => $v) {
                $out[$k] = [$v];
            }
            return $out;
        }

        public function get_content_type()
        {
            $ct = $this->get_header('content_type');
            if ($ct === null) {
                return null;
            }
            $parts = explode(';', $ct, 2);
            $value = strtolower(trim($parts[0]));
            $sub = explode('/', $value, 2);
            return ['value' => $value, 'type' => $sub[0], 'subtype' => $sub[1] ?? '', 'parameters' => trim($parts[1] ?? '')];
        }

        public function offsetExists($offset): bool
        {
            return $this->has_param($offset);
        }

        public function offsetGet($offset): mixed
        {
            return $this->get_param($offset);
        }

        public function offsetSet($offset, $value): void
        {
            $this->set_param($offset, $value);
        }

        public function offsetUnset($offset): void
        {
            foreach (array_keys($this->params) as $type) {
                unset($this->params[$type][$offset]);
            }
        }
    }
}

if (!class_exists('WP_REST_Response')) {
    class WP_REST_Response
    {
        public $data;
        public $headers = [];
        public $status = 200;

        public function __construct($data = null, $status = 200, $headers = [])
        {
            $this->data = $data;
            $this->status = (int)$status;
            $this->headers = (array)$headers;
        }

        public function get_data()
        {
            return $this->data;
        }

        public function set_data($data): void
        {
            $this->data = $data;
        }

        public function get_status()
        {
            return $this->status;
        }

        public function set_status($code): void
        {
            $this->status = (int)$code;
        }

        public function get_headers()
        {
            return $this->headers;
        }

        public function header($key, $value, $replace = true): void
        {
            if ($replace || !isset($this->headers[$key])) {
                $this->headers[$key] = (string)$value;
            } else {
                $this->headers[$key] .= ', ' . $value;
            }
        }

        public function set_headers($headers): void
        {
            $this->headers = (array)$headers;
        }
    }
}
