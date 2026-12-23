package main

import (
	"os"
	"strconv"

	"github.com/gin-gonic/gin"
)

type Item struct {
	SKU        string `json:"sku" binding:"required,max=20"`
	Quantity   int64  `json:"quantity" binding:"min=1,max=100"`
	PriceCents int64  `json:"price_cents" binding:"min=1"`
}

type Order struct {
	Email string `json:"email" binding:"required,email"`
	Note  string `json:"note" binding:"max=200"`
	Items []Item `json:"items" binding:"min=1,max=50,dive"`
}

type Message struct {
	Message string `json:"message"`
}

type Receipt struct {
	UserID     int64 `json:"user_id"`
	Lines      int   `json:"lines"`
	TotalCents int64 `json:"total_cents"`
}

func total(o *Order) (sum int64) {
	for i := range o.Items {
		sum += o.Items[i].Quantity * o.Items[i].PriceCents
	}
	return
}

func main() {
	gin.SetMode(gin.ReleaseMode)
	r := gin.New()
	r.GET("/api/plaintext", func(c *gin.Context) { c.String(200, "Hello, World!") })
	r.GET("/api/json", func(c *gin.Context) { c.JSON(200, Message{"Hello, World!"}) })
	r.POST("/api/users/:id/orders", func(c *gin.Context) {
		id, err := strconv.ParseInt(c.Param("id"), 10, 64)
		if err != nil {
			c.Status(404)
			return
		}
		var order Order
		if err := c.ShouldBindJSON(&order); err != nil {
			c.JSON(422, gin.H{"error": err.Error()})
			return
		}
		c.JSON(200, Receipt{id, len(order.Items), total(&order)})
	})
	if err := r.Run("127.0.0.1:" + os.Getenv("PORT")); err != nil {
		panic(err)
	}
}
