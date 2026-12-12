# frozen_string_literal: true

# Conformance tests for wprs/sdk/ruby/wprs.rb Wprs::Host.get_post_meta_batch

require 'json'
require_relative '../ruby/wprs'

fixture_path = File.expand_path('post_meta_batch_cases.json', __dir__)
fixture = JSON.parse(File.read(fixture_path))

class MockHostFile
  def initialize(on_request)
    @on_request = on_request
    @buf = +''
  end

  def write(data)
    @buf << data
  end

  def flush; end

  def read
    @on_request.call(@buf)
  end
end

$wprs_mock_calls = []
$wprs_mock_response = { 'ok' => true, 'data' => {} }

class << File
  alias original_open_for_wprs open

  def open(path, *args, &block)
    if path == '/wprs/host_call'
      fh = MockHostFile.new(lambda { |raw|
        $wprs_mock_calls << JSON.parse(raw)
        Wprs::JsonCodec.dump($wprs_mock_response)
      })
      return block ? block.call(fh) : fh
    end
    original_open_for_wprs(path, *args, &block)
  end
end

def assert_eq(actual, expected, msg)
  raise "#{msg}: expected #{expected.inspect}, got #{actual.inspect}" unless actual == expected
end

def run_suite(fixture, label)
  fixture['cases'].each do |tc|
    $wprs_mock_calls = []
    $wprs_mock_response = { 'ok' => true, 'data' => tc['host_data'] }
    res = Wprs::Host.get_post_meta_batch(tc['post_ids'], tc['keys'])
    assert_eq($wprs_mock_calls.length, 1, "#{label}/#{tc['name']}: host call count")
    assert_eq(
      $wprs_mock_calls[0],
      { 'op' => 'get_post_meta_batch', 'post_ids' => tc['post_ids'], 'keys' => tc['keys'] },
      "#{label}/#{tc['name']}: wire payload"
    )
    assert_eq(res, tc['host_data'], "#{label}/#{tc['name']}: decoded result")
  end

  # Omitted keys sends []
  $wprs_mock_calls = []
  $wprs_mock_response = { 'ok' => true, 'data' => { '10' => { '_a' => '1' } } }
  assert_eq(Wprs::Host.get_post_meta_batch([10]), { '10' => { '_a' => '1' } }, "#{label}/default_keys")
  assert_eq(
    $wprs_mock_calls,
    [{ 'op' => 'get_post_meta_batch', 'post_ids' => [10], 'keys' => [] }],
    "#{label}/default_keys payload"
  )

  # Nil post_ids / nil keys normalize to []
  $wprs_mock_calls = []
  $wprs_mock_response = { 'ok' => true, 'data' => {} }
  assert_eq(Wprs::Host.get_post_meta_batch(nil, nil), {}, "#{label}/nil_args")
  assert_eq(
    $wprs_mock_calls,
    [{ 'op' => 'get_post_meta_batch', 'post_ids' => [], 'keys' => [] }],
    "#{label}/nil_args payload"
  )

  # Null data normalizes to {}
  $wprs_mock_calls = []
  $wprs_mock_response = { 'ok' => true, 'data' => nil }
  assert_eq(
    Wprs::Host.get_post_meta_batch(fixture['null_data_case']['post_ids'], fixture['null_data_case']['keys']),
    {},
    "#{label}/null_data"
  )

  # Host error raises RuntimeError
  $wprs_mock_calls = []
  $wprs_mock_response = { 'ok' => false, 'error' => fixture['error_case']['error'] }
  raised = false
  begin
    Wprs::Host.get_post_meta_batch(fixture['error_case']['post_ids'], fixture['error_case']['keys'])
  rescue RuntimeError => e
    raised = true
    raise "#{label}/error_case: unexpected message #{e.message}" unless e.message.include?(fixture['error_case']['error'])
  end
  raise "#{label}/error_case: expected RuntimeError" unless raised
end

# Pass 1: stdlib JSON
run_suite(fixture, 'stdlib-json')

# Pass 2: pure-Ruby fallback codec (used inside ruby-3.2.2-slim.wasm)
Wprs::JsonCodec.singleton_class.class_eval do
  alias_method :orig_dump, :dump
  alias_method :orig_parse, :parse
  define_method(:dump) { |obj| encode_value(obj) }
  define_method(:parse) { |str| Wprs::JsonCodec::Parser.new(str.to_s).parse }
end
run_suite(fixture, 'pure-ruby-codec')

puts "ruby conformance: PASS (#{(fixture['cases'].length + 4) * 2} checks across stdlib + pure-ruby codec)"
