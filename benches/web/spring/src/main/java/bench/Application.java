package bench;

import com.fasterxml.jackson.annotation.JsonProperty;
import jakarta.validation.Valid;
import jakarta.validation.constraints.*;
import java.util.List;
import org.springframework.boot.SpringApplication;
import org.springframework.boot.autoconfigure.SpringBootApplication;
import org.springframework.web.bind.annotation.*;

@SpringBootApplication
@RestController
@RequestMapping("/api")
public class Application {
    record Message(String message) {}

    record Item(
            @NotBlank @Size(max = 20) String sku,
            @Min(1) @Max(100) int quantity,
            @Min(1) @JsonProperty("price_cents") long priceCents) {}

    record Order(
            @NotBlank @Email String email,
            @Size(max = 200) String note,
            @NotNull @Size(min = 1, max = 50) List<@Valid Item> items) {}

    record Receipt(
            @JsonProperty("user_id") long userId, int lines, @JsonProperty("total_cents") long totalCents) {}

    @GetMapping("/plaintext")
    String plaintext() {
        return "Hello, World!";
    }

    @GetMapping("/json")
    Message json() {
        return new Message("Hello, World!");
    }

    @PostMapping("/users/{id}/orders")
    Receipt order(@PathVariable long id, @Valid @RequestBody Order order) {
        long total = 0;
        for (var item : order.items()) total += item.quantity() * item.priceCents();
        return new Receipt(id, order.items().size(), total);
    }

    public static void main(String[] args) {
        SpringApplication.run(Application.class, args);
    }
}
