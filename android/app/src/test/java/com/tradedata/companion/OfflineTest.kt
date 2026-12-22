package com.tradedata.companion

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

class OfflineTest {
    private fun lead(rev:Int, name:String) = JSONObject("""{"key":"a","rev":$rev,"body":{"name":"$name","tasks":[{"done":false,"due":"2000-01-01"},{"done":true,"due":"2000-01-02"}]}}""")
    @Test fun pendingEditSurvivesRefresh() {
        val rows=JSONObject().put("a",lead(1,"Phone").put("dirty",true))
        mergeRemote(rows,lead(1,"Before"))
        assertEquals("Phone",rows.getJSONObject("a").body().getString("name"))
        assertFalse(rows.getJSONObject("a").has("conflict"))
        mergeRemote(rows,lead(2,"Windows"))
        val local=rows.getJSONObject("a")
        assertEquals("Phone",local.body().getString("name"))
        assertEquals("Windows",local.getJSONObject("conflict").body().getString("name"))
    }
    @Test fun cleanRecordAndFollowUps() {
        val rows=JSONObject().put("a",lead(1,"Before"))
        mergeRemote(rows,lead(2,"Windows"))
        assertEquals("Windows",rows.getJSONObject("a").body().getString("name"))
        assertEquals(1,dueToday(JSONObject().put("leads",rows)))
    }
}
