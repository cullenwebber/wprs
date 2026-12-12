using System;
using System.Collections.Generic;
using System.IO;
using System.Text.Json.Nodes;
using Wprs;

internal static class Program
{
    private static void Assert(bool cond, string message)
    {
        if (!cond) throw new Exception($"Assertion failed: {message}");
    }

    private static int Main()
    {
        var fixturePath = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "../../../../post_meta_batch_cases.json"));
        if (!File.Exists(fixturePath))
        {
            fixturePath = Path.GetFullPath(Path.Combine(Directory.GetCurrentDirectory(), "../post_meta_batch_cases.json"));
        }

        var fixture = JsonNode.Parse(File.ReadAllText(fixturePath))!.AsObject();
        var calls = new List<JsonObject>();
        JsonObject nextResponse = new() { ["ok"] = true, ["data"] = new JsonObject() };

        WprsHost.RawHostCall = reqJson =>
        {
            var parsed = JsonNode.Parse(reqJson)!.AsObject();
            calls.Add(parsed);
            return nextResponse.ToJsonString();
        };

        var cases = fixture["cases"]!.AsArray();
        foreach (var node in cases)
        {
            var tc = node!.AsObject();
            var name = tc["name"]!.GetValue<string>();
            var postIds = new List<long>();
            foreach (var id in tc["post_ids"]!.AsArray()) postIds.Add(id!.GetValue<long>());
            var keys = new List<string>();
            foreach (var k in tc["keys"]!.AsArray()) keys.Add(k!.GetValue<string>());

            calls.Clear();
            nextResponse = new JsonObject
            {
                ["ok"] = true,
                ["data"] = tc["host_data"]!.DeepClone(),
            };

            var result = WprsHost.GetPostMetaBatch(postIds, keys);
            Assert(calls.Count == 1, $"{name}: expected 1 host call");
            Assert(calls[0]["op"]!.GetValue<string>() == "get_post_meta_batch", $"{name}: op mismatch");
            Assert(calls[0]["post_ids"]!.AsArray().Count == postIds.Count, $"{name}: post_ids length mismatch");
            Assert(calls[0]["keys"]!.AsArray().Count == keys.Count, $"{name}: keys length mismatch");

            var expectedData = tc["host_data"]!.AsObject();
            Assert(result.Count == expectedData.Count, $"{name}: result post count mismatch");
            foreach (var (pid, metaNode) in expectedData)
            {
                Assert(result.ContainsKey(pid), $"{name}: missing post {pid}");
                var expectedMeta = metaNode!.AsObject();
                Assert(result[pid].Count == expectedMeta.Count, $"{name}: meta count mismatch for {pid}");
                foreach (var (mk, mv) in expectedMeta)
                {
                    Assert(result[pid][mk] == mv!.GetValue<string>(), $"{name}: value mismatch for {pid}.{mk}");
                }
            }
        }

        // Default keys = null sends empty array []
        calls.Clear();
        nextResponse = new JsonObject
        {
            ["ok"] = true,
            ["data"] = new JsonObject { ["10"] = new JsonObject { ["_a"] = "1" } },
        };
        var defaultRes = WprsHost.GetPostMetaBatch(new long[] { 10 });
        Assert(calls.Count == 1 && calls[0]["keys"]!.AsArray().Count == 0, "default keys should send []");
        Assert(defaultRes["10"]["_a"] == "1", "default keys result mismatch");

        // Null host data normalizes to empty dictionary
        calls.Clear();
        nextResponse = new JsonObject { ["ok"] = true, ["data"] = null };
        var nullRes = WprsHost.GetPostMetaBatch(new long[] { 99 }, new[] { "_missing" });
        Assert(nullRes.Count == 0, "null host data should normalize to empty dictionary");

        // Host error throws InvalidOperationException
        var errCase = fixture["error_case"]!.AsObject();
        var errMsg = errCase["error"]!.GetValue<string>();
        calls.Clear();
        nextResponse = new JsonObject { ["ok"] = false, ["error"] = errMsg };
        bool threw = false;
        try
        {
            WprsHost.GetPostMetaBatch(new long[] { 1, 2 }, new[] { "_price" });
        }
        catch (InvalidOperationException ex)
        {
            threw = ex.Message.Contains(errMsg, StringComparison.Ordinal);
        }
        Assert(threw, "expected InvalidOperationException containing host error");

        Console.WriteLine($"csharp conformance: PASS ({cases.Count + 3} checks)");
        return 0;
    }
}
